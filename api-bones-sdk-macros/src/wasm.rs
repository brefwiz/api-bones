// SPDX-License-Identifier: MIT
//! The wasm32 exports of a `#[client]` impl.
//!
//! Each client becomes a wasm class named `<svc>__<Type>`. Its constructor
//! export is `<svc>__<Type>__new(base_url, host, options, wrapper, runtime)`,
//! built from the type's `from_host(base_url: String, host: JsValue, ..) ->
//! Result<Self, Error>`. `options` is a `Uint8Array` holding the options
//! message; a `from_host` takes that message as its one further parameter, and
//! a client without one takes an empty `options`. `wrapper` and `runtime` are
//! the boundary versions the generated wrapper and the runtime were built for;
//! the constructor refuses with `SDK_BOUNDARY_MISMATCH` when either is not
//! `api_bones_sdk::BOUNDARY`. The class also has two static exports that need
//! no instance: `__api_bones_sdk_boundary()`, the plain `u32` boundary version,
//! readable across a mismatch, and `__api_bones_sdk_build_info()`, the
//! `bones.sdk.v1.BuildInfo` bytes. Each export is a method named
//! `<svc>__<Type>__<method>`, gated by the features `sdk-all`, `sdk-<surface>`
//! and `sdk-m-<method>`.
//!
//! No export takes or returns JSON text. Every value that crosses is a
//! `Uint8Array` holding the protobuf encoding of a message, and every export is
//! a thin shell over the Rust method:
//!
//! - The arguments are one message declared in proto, named by the model
//!   (`#[client(proto = ..)]` gives `<proto>::<Method>Args`, and
//!   `#[export(args = ..)]` names another). The shell decodes it strictly and
//!   binds each parameter by the name of the message field it is, so a missing,
//!   renamed or mistyped field fails to compile rather than crossing wrongly.
//!   An export without parameters takes the empty message. A result is the
//!   message itself; a scalar result is its `google.protobuf` wrapper message
//!   and a unit result is the empty message. Each message path is checked
//!   against the proto name the model recorded, in a constant.
//! - An async export takes `(args, traceparent, tracestate, baggage, signal)`
//!   and returns a `Promise`. The call runs inside `CallCtx::scope`, so the
//!   call helper reads the caller's trace fields. The promise resolves to the
//!   result bytes and rejects with `bones.sdk.v1.CallError` bytes.
//! - A list or batch export is a plain `fn` that returns the handle; `async` on
//!   one is refused. A stream export is `async`, because opening a stream awaits
//!   the call.
//! - An export that returns a handle returns, at once, a class with `next()`,
//!   `cancel()` and `span()`. An abort of `signal` cancels a stream or batch
//!   handle; a list takes it as below. For
//!   a stream or a batch the call that opens the handle runs on the first
//!   `next()`, and `span()` is undefined until the handle opened. A stream
//!   that holds objects looks their handles up again at that first `next()`:
//!   a released one fails the read, sends nothing and drops the held objects.
//! - A list is opened at once and sends nothing until it is read, so every list
//!   rule is the core's: its class forwards `next()`, `firstPage()`,
//!   `setPrefetch(pages)`, `resumeAt(cursor)`, `cancel()`, `leave()` (for the generated adapter
//!   only) and `span()` to the kept list, which has
//!   taken a read when `next()` or `firstPage()` returns its promise. Arguments
//!   that do not read are what the first read rejects with. An abort of
//!   `signal` aborts the list in the core, which records why the walk ended:
//!   a pending read, or else the next one, rejects with `canceled`, once;
//!   every later `next()` resolves to undefined and `firstPage()` rejects
//!   with `canceled`. Under a `signal` already aborted no call is made. The
//!   class has no abort member: `cancel()` ends a list with nothing to
//!   reject.
//! - `next()` resolves to `bones.sdk.v1.Page` bytes for a list, the item message for a stream and
//!   `bones.sdk.v1.BatchChunk` bytes for a batch.
//! - A sync export takes `args` and returns the result bytes or throws the
//!   `CallError` bytes.
//!
//! Everything the code touches outside the crate is reached through
//! `api_bones_sdk::__private`.

use std::collections::BTreeSet;

use api_bones_sdk_model::ty::Env;
use api_bones_sdk_model::{
    Client, Export, HandleKind, HostAnswer, HostArg, HostInterface, Input, ObjectField, ProtoRef,
    Return, Shape, StaticObject, Wire, credential_class_name, export_name, gate_features,
    is_call_env, typescript_name,
};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{FnArg, Ident, ImplItem, ItemImpl, ItemTrait, Pat, Signature, TraitItem, Type};

use crate::common::{Extras, Opened, head, is_constructor, private, upper_camel};

pub(crate) fn named(error: &(impl ToString + ?Sized)) -> syn::Error {
    syn::Error::new(Span::call_site(), error.to_string())
}

/// The attribute that compiles an item only for wasm32 with one of the
/// features on.
fn gate(features: &BTreeSet<String>) -> TokenStream {
    export_gate(features, None)
}

/// [`gate`], and the export's own feature when it is gated.
fn export_gate(features: &BTreeSet<String>, own: Option<&String>) -> TokenStream {
    let features = features.iter();
    let own = own.map(|name| quote!(, feature = #name));
    quote!(#[cfg(all(target_arch = "wasm32", any(#(feature = #features),*) #own))])
}

/// The attribute of a method inside a class impl.
///
/// wasm-bindgen's impl expansion takes over a method's own attributes only
/// when their path starts with `wasm_bindgen` (it matches the first segment),
/// and it strips them, so this name is never resolved and needs no import in
/// the consumer. A full path such as `::api_bones_sdk::__private::...` would
/// be left on the method and expand on its own as a free function: `self`
/// outside an impl, an unnamed `const` inside one, and the default
/// `wasm_bindgen` crate path the consumer does not depend on.
fn method_attr() -> TokenStream {
    quote!(wasm_bindgen)
}

/// The attribute that makes a struct a wasm class. The struct expansion is a
/// derive whose path is the option's value, so the option is needed here.
fn struct_attr(name: &str) -> TokenStream {
    let private = private();
    quote! {
        #[#private::wasm_bindgen::prelude::wasm_bindgen(
            wasm_bindgen = #private::wasm_bindgen,
            js_name = #name
        )]
    }
}

/// The attribute that makes an impl a wasm class impl. The impl expansion does
/// not read a `wasm_bindgen = <path>` option, so none is given: the plain
/// `wasm_bindgen::` paths it emits resolve through the `use` of the block the
/// client sits in.
fn impl_attr(name: &str) -> TokenStream {
    let private = private();
    quote!(#[#private::wasm_bindgen::prelude::wasm_bindgen(js_class = #name)])
}

/// A `Uint8Array` holding `bytes`, a `Vec<u8>` expression.
fn uint8(bytes: &TokenStream) -> TokenStream {
    let private = private();
    quote!(#private::js_sys::Uint8Array::from(#bytes.as_slice()))
}

/// The `uint8` array as a `JsValue`.
fn js_bytes(bytes: &TokenStream) -> TokenStream {
    let private = private();
    let array = uint8(bytes);
    quote!(#private::wasm_bindgen::JsValue::from(#array))
}

/// The `JsValue` an export throws or rejects with for `error`, an
/// `&api_bones_sdk::Error` expression: the `bones.sdk.v1.CallError` bytes.
fn rejection(error: &TokenStream) -> TokenStream {
    let private = private();
    js_bytes(&quote!(#private::encode_call_error(#error)))
}

/// The Rust path of a message the model recorded.
pub(crate) fn message_path(message: &ProtoRef) -> syn::Result<syn::Path> {
    syn::parse_str(&message.path).map_err(|error| named(&error))
}

/// The bytes of the value behind `value`, an expression of type `&T`, as the
/// message `wire` names: a message as itself, a scalar in its
/// `google.protobuf` wrapper, and no value as the empty message.
pub(crate) fn encode(wire: &Wire, value: &TokenStream) -> TokenStream {
    let private = private();
    match wire {
        Wire::Empty => quote!({
            let () = *#value;
            ::std::vec::Vec::new()
        }),
        Wire::Wrapper(_) => quote!(#private::encode_wrapped(#value)),
        Wire::Message(_) => quote!(#private::encode_message(#value)),
    }
}

/// A constant that does not compile unless the generated type at `message`'s
/// path is the proto message the model recorded, so the Rust side and the
/// descriptor the generator reads cannot name different messages.
pub(crate) fn guard(gate: &TokenStream, message: &ProtoRef) -> syn::Result<TokenStream> {
    let private = private();
    let path = message_path(message)?;
    let name = &message.full_name;
    Ok(quote! {
        #gate
        const _: () = ::core::assert!(
            #private::same_name(<#path as #private::MessageName>::FULL_NAME, #name),
            "the message a path names is not the one the model recorded",
        );
    })
}

/// The guards of every message `wires` name.
pub(crate) fn guards<'a>(
    gate: &TokenStream,
    wires: impl IntoIterator<Item = &'a Wire>,
) -> syn::Result<TokenStream> {
    let mut out = TokenStream::new();
    for wire in wires {
        if let Wire::Message(message) = wire {
            out.extend(guard(gate, message)?);
        }
    }
    Ok(out)
}

/// The pieces of one export's shell that every kind of shell shares.
struct Parts {
    js: String,
    shell: syn::Ident,
    reads: TokenStream,
    call: TokenStream,
}

/// The parameters of an async shell: the arguments, the trace fields and the
/// signal.
fn async_params(object: bool, objects: &[Ident]) -> TokenStream {
    let (receiver, objects) = object_params(object, objects);
    call_params(&receiver, &objects)
}

/// [`async_params`] with the receiver and the object parameters spelled; a free
/// function has an empty receiver.
fn call_params(receiver: &TokenStream, objects: &TokenStream) -> TokenStream {
    let private = private();
    let signal = quote!(#private::web_sys::AbortSignal);
    let bytes = quote!(#private::js_sys::Uint8Array);
    quote! {
        #receiver
        __args: #bytes,
        __traceparent: ::core::option::Option<::std::string::String>,
        __tracestate: ::core::option::Option<::std::string::String>,
        __baggage: ::core::option::Option<::std::string::String>,
        __signal: ::core::option::Option<#signal>
        #objects,
    }
}

/// The call of an async export, run under the caller's trace fields: `reads`
/// parse the arguments, then `body` runs.
fn scoped(reads: &TokenStream, body: &TokenStream) -> TokenStream {
    quote! {
        ::api_bones_sdk::CallCtx::scope(
            ::api_bones_sdk::CallCtx {
                traceparent: __traceparent,
                tracestate: __tracestate,
                baggage: __baggage,
                prefetch: ::core::option::Option::None,
            },
            async move {
                #reads
                #body
            },
        )
    }
}

/// What the shell of an export reads of its Rust item: the name, the parameters
/// after the receiver with their types, whether it is `async` and the type it
/// returns. A method, a function and a constant are all read through it.
pub(crate) struct Member {
    pub(crate) ident: Ident,
    pub(crate) params: Vec<Ident>,
    pub(crate) inputs: Vec<(Ident, Type)>,
    pub(crate) asyncness: bool,
    pub(crate) output: Option<Type>,
    /// Whether the member has a native binding: false under `ffi = false`.
    pub(crate) ffi: bool,
}

impl Member {
    /// Each host interface parameter, in parameter order: its name, its type
    /// and its trait's path with the last segment renamed by `rename`.
    pub(crate) fn host_inputs<'a>(
        &'a self,
        export: &'a Export,
        rename: fn(&Ident) -> Ident,
    ) -> impl Iterator<Item = (&'a Ident, &'a Type, syn::Path)> {
        self.inputs
            .iter()
            .zip(export.input.params())
            .filter(|(_, param)| param.host)
            .filter_map(move |((name, ty), _)| {
                let mut path = Env::host_param(ty)?.clone();
                let last = path.segments.last_mut()?;
                last.ident = rename(&last.ident);
                Some((name, ty, path))
            })
    }

    /// Whether the last parameter is the `CallEnv` the package passes.
    pub(crate) fn takes_env(&self) -> bool {
        self.inputs.last().is_some_and(|(_, ty)| is_call_env(ty))
    }

    /// A method or function, from its signature.
    pub(crate) fn of_fn(sig: &Signature) -> Self {
        let inputs: Vec<(Ident, Type)> = sig
            .inputs
            .iter()
            .filter_map(|input| match input {
                FnArg::Typed(typed) => match &*typed.pat {
                    Pat::Ident(ident) => Some((ident.ident.clone(), (*typed.ty).clone())),
                    _ => None,
                },
                FnArg::Receiver(_) => None,
            })
            .collect();
        let output = match &sig.output {
            syn::ReturnType::Type(_, ty) => Some((**ty).clone()),
            syn::ReturnType::Default => None,
        };
        Self {
            ident: sig.ident.clone(),
            params: inputs.iter().map(|(name, _)| name.clone()).collect(),
            inputs,
            asyncness: sig.asyncness.is_some(),
            output,
            ffi: true,
        }
    }

    /// A constant: no parameter, never `async`, its type is what it returns.
    pub(crate) fn of_const(ident: &Ident, ty: &Type) -> Self {
        Self {
            ident: ident.clone(),
            params: Vec::new(),
            inputs: Vec::new(),
            asyncness: false,
            output: Some(ty.clone()),
            ffi: true,
        }
    }

    /// The member as its `#[export]` attribute among `attrs` marks it. The
    /// model has already refused an attribute that does not parse.
    pub(crate) fn marked_by(mut self, attrs: &[syn::Attribute]) -> Self {
        self.ffi = !api_bones_sdk_model::attrs::find(attrs, "export")
            .and_then(|attr| api_bones_sdk_model::attrs::tokens(attr).ok())
            .and_then(|args| api_bones_sdk_model::attrs::ExportArgs::parse(args).ok())
            .is_some_and(|args| args.ffi_off);
        self
    }

    /// The exported members of `item`, in source order, the same members and
    /// the same order as the model's exports: a constructor is none.
    pub(crate) fn of_impl(item: &ItemImpl) -> Vec<Self> {
        let marked = |attrs: &[syn::Attribute]| {
            api_bones_sdk_model::attrs::find(attrs, "export").is_some() && !is_constructor(attrs)
        };
        item.items
            .iter()
            .filter_map(|member| match member {
                ImplItem::Fn(function) if marked(&function.attrs) => {
                    Some(Self::of_fn(&function.sig).marked_by(&function.attrs))
                }
                ImplItem::Const(constant) if marked(&constant.attrs) => {
                    Some(Self::of_const(&constant.ident, &constant.ty).marked_by(&constant.attrs))
                }
                _ => None,
            })
            .collect()
    }
}

/// Where a client's receiver-less exports live: an associated item of the
/// impl's type, or an item of the client module.
pub(crate) enum Home<'a> {
    /// The type of a `#[client]` impl.
    Impl(&'a Type),
    /// The name of a `#[client]` module, a sibling of the expansion.
    Module(&'a Ident),
}

/// The call of the Rust item an export wraps: a method of the shared instance,
/// an associated function or constant of the client type, or an item of the
/// client module.
pub(crate) fn call_of(
    home: &Home<'_>,
    function: &Member,
    export: &Export,
    args: &[TokenStream],
) -> TokenStream {
    let method = &function.ident;
    let path = match home {
        Home::Impl(self_ty) => quote!(<#self_ty>::#method),
        Home::Module(module) => quote!(self::#module::#method),
    };
    match export.shape {
        Shape::Method => quote!(__client.#method(#(#args),*)),
        Shape::Function => quote!(#path(#(#args),*)),
        Shape::Constant => path,
    }
}

/// The messages an export's arguments and its result cross as.
pub(crate) fn messages_of(export: &Export) -> Vec<&Wire> {
    let result = match &export.ret {
        Return::Unit | Return::Object { .. } => None,
        Return::Value(wire) | Return::Optional(wire) => Some(wire),
        Return::Result { ok, .. } => Some(ok),
        Return::Handle { item, .. } => Some(item),
    };
    std::iter::once(&export.args).chain(result).collect()
}

/// The statements that run a sync export's `call` and encode what it returns.
pub(crate) fn sync_outcome_of(export: &Export, call: &TokenStream) -> syn::Result<TokenStream> {
    match &export.ret {
        Return::Unit => Ok(quote! {
            #call;
            ::core::result::Result::Ok(::std::vec::Vec::new())
        }),
        Return::Result { ok, .. } => {
            let encoded = encode(ok, &quote!(&__out));
            Ok(quote! {
                let __out = #call.map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)?;
                ::core::result::Result::Ok(#encoded)
            })
        }
        Return::Value(wire) => {
            let encoded = encode(wire, &quote!(&__out));
            Ok(quote! {
                let __out = #call;
                ::core::result::Result::Ok(#encoded)
            })
        }
        Return::Optional(_) => {
            let private = private();
            Ok(quote! {
                let __out = #call;
                ::core::result::Result::Ok(#private::encode_optional(__out.as_ref()))
            })
        }
        Return::Handle { .. } => Err(named("a sync export never returns a handle")),
        Return::Object { name, error } => {
            let kept = object_put(name);
            let call = if error.is_some() {
                quote!(#call.map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)?)
            } else {
                call.clone()
            };
            Ok(quote! {
                let __out = #call;
                ::core::result::Result::Ok(#kept)
            })
        }
    }
}

/// The struct that implements the host interface `name` over a host's value.
fn adapter_ident(name: &Ident) -> Ident {
    format_ident!("__Host{}", name)
}

/// The wasm adapter of a `#[client(host)]` trait: `__Host<Trait>`, whose
/// methods ask the host's value for a boolean, or for a boolean or a refusal
/// as each declares, passing each parameter as the
/// JavaScript value of its kind. Each method is bound to the fields of its
/// arguments message by name, so the compiler checks the two against each
/// other.
pub(crate) fn host_adapter(item: &ItemTrait, host: &HostInterface) -> syn::Result<TokenStream> {
    let private = private();
    let name = &item.ident;
    let adapter = adapter_ident(name);
    let visibility = &item.vis;
    let gate = quote!(#[cfg(all(target_arch = "wasm32", feature = "wasm"))]);
    let value = quote!(#private::wasm_bindgen::JsValue);
    let bytes = quote!(#private::js_sys::Uint8Array);
    let declared = item.items.iter().filter_map(|member| match member {
        TraitItem::Fn(method) => Some(&method.sig),
        _ => None,
    });
    let mut methods = Vec::new();
    let mut bindings = Vec::new();
    let mut checks = TokenStream::new();
    for (method, signature) in host.methods.iter().zip(declared) {
        let js = typescript_name(&method.name);
        let ident = &signature.ident;
        let names: Vec<Ident> = method
            .params
            .iter()
            .map(|param| format_ident!("{}", param.name))
            .collect();
        let values =
            method
                .params
                .iter()
                .zip(&names)
                .map(|(param, name)| match HostArg::of(&param.ty) {
                    Some(HostArg::String) if param.by_ref => quote!(#value::from_str(#name)),
                    Some(HostArg::String) => quote!(#value::from_str(&#name)),
                    Some(HostArg::Bool) => quote!(#value::from_bool(#name)),
                    Some(HostArg::Bytes) if param.by_ref => {
                        quote!(#value::from(#bytes::from(#name)))
                    }
                    Some(HostArg::Bytes) => quote!(#value::from(#bytes::from(#name.as_slice()))),
                    Some(HostArg::Int64) | None => quote!(#value::from(#name)),
                });
        let passed = method.params.iter().zip(&names).map(|(param, name)| {
            if param.by_ref {
                quote!(&#name)
            } else {
                quote!(#name)
            }
        });
        let (ask, answer) = match &method.answer {
            HostAnswer::Bool => (quote!(ask_bool), quote!(bool)),
            HostAnswer::Fallible => (
                quote!(try_ask_bool),
                quote!(::core::result::Result<bool, ::api_bones_sdk::HostUnavailable>),
            ),
            HostAnswer::Bytes => (quote!(ask_bytes), quote!(::api_bones_sdk::HostBytes<'_>)),
            HostAnswer::Message(message) => {
                checks.extend(guard(&gate, message)?);
                let message = message_path(message)?;
                (
                    quote!(ask_message),
                    quote!(::api_bones_sdk::HostMessage<'_, #message>),
                )
            }
        };
        methods.push(quote! {
            #signature {
                self.0.#ask(#js, &[#(#values),*])
            }
        });
        let path = message_path(&method.args)?;
        bindings.push(quote! {
            const _: fn(#path, &dyn #name) -> #answer = |__message, __host| {
                let #path { #(#names,)* .. } = __message;
                __host.#ident(#(#passed),*)
            };
        });
        checks.extend(guard(&gate, &method.args)?);
    }
    Ok(quote! {
        #gate
        #[doc(hidden)]
        #visibility struct #adapter(#visibility #private::HostInterface);

        #gate
        impl #name for #adapter {
            #(#methods)*
        }

        #gate
        const _: fn(#private::HostInterface) = |__host| {
            let _: &dyn #name = &#adapter(__host);
        };

        #checks

        #gate
        const _: () = {
            #(#bindings)*
        };
    })
}

/// The handle bytes of `__out`, an object of the type `name`, kept in the
/// module's table.
pub(crate) fn object_put(name: &str) -> TokenStream {
    let private = private();
    let ty = format_ident!("{}", name);
    quote!(#private::object_put::<#ty>(::std::sync::Arc::new(__out))?)
}

/// The parameter list of the shell of an export of an object class: the
/// handle of the object first, then the shell's own parameters.
fn object_params(object: bool, objects: &[Ident]) -> (TokenStream, TokenStream) {
    let private = private();
    let bytes = quote!(#private::js_sys::Uint8Array);
    let receiver = if object {
        quote!(__handle: #bytes,)
    } else {
        quote!(&self,)
    };
    (receiver, quote!(#(, #objects: #bytes)*))
}

/// The wasm class through which a host asks the credential object `ty` for
/// its answer and its peers: `answer(handle, refresh, signal)` resolves to the
/// bytes of a `bones.sdk.v1.CredentialAnswer` computed from
/// `CredentialSource::current`, and `peers(handle)` returns the bytes of a
/// `bones.sdk.v1.CredentialPeers` computed from `CredentialSource::peers`.
pub(crate) fn credential_class(service: &str, ty: &Ident) -> syn::Result<TokenStream> {
    let name = credential_class_name(service, &ty.to_string()).map_err(|error| named(&error))?;
    let class = format_ident!("ApiBonesJsCredential{}", ty);
    let private = private();
    let struct_attr = struct_attr(&name);
    let impl_attr = impl_attr(&name);
    let method = method_attr();
    let delivered = js_bytes(&quote!(__bytes));
    let bytes = quote!(#private::js_sys::Uint8Array);
    let declared = uint8(&quote!(#private::object_peers(&*__object)));
    let rejected = rejection(&quote!(&__error));
    Ok(quote! {
        #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
        const _: () = {
            use #private::wasm_bindgen;

            #struct_attr
            pub struct #class {}

            #impl_attr
            impl #class {
                #[#method(js_name = "answer")]
                pub fn answer_js(
                    handle: #bytes,
                    refresh: bool,
                    signal: ::core::option::Option<#private::web_sys::AbortSignal>,
                ) -> #private::js_sys::Promise {
                    let __object = #private::object_get::<#ty>(&handle.to_vec());
                    #private::promise(signal, async move {
                        let __bytes = #private::object_credential(__object?, refresh).await?;
                        ::core::result::Result::Ok(#delivered)
                    })
                }

                #[#method(js_name = "peers")]
                pub fn peers_js(
                    handle: #bytes,
                ) -> ::core::result::Result<#bytes, #private::wasm_bindgen::JsValue> {
                    let __object = #private::object_get::<#ty>(&handle.to_vec())
                        .map_err(|__error| #rejected)?;
                    ::core::result::Result::Ok(#declared)
                }
            }
        };
    })
}

/// The wasm function `<svc>__<T>__static_<NAME>` that answers a handle of a
/// copy of the static, and the bounds its type needs.
pub(crate) fn static_class(service: &str, held: &StaticObject) -> syn::Result<TokenStream> {
    let js = export_name(service, &held.ty, &format!("static_{}", held.name))
        .map_err(|error| named(&error))?;
    let ty = format_ident!("{}", held.ty);
    let name = format_ident!("{}", held.name);
    let private = private();
    let put = object_put(&held.ty);
    let rejected = rejection(&quote!(&__error));
    Ok(quote! {
        const _: fn() = || {
            fn copied_object<T: ::api_bones_sdk::ObjectType + ::core::marker::Copy>() {}
            copied_object::<#ty>();
        };
        #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
        const _: () = {
            use #private::wasm_bindgen;

            #[wasm_bindgen::prelude::wasm_bindgen(js_name = #js)]
            pub fn held_static(
            ) -> ::core::result::Result<#private::js_sys::Uint8Array, wasm_bindgen::JsValue> {
                (|| -> ::core::result::Result<_, ::api_bones_sdk::Error> {
                    let __out = #name;
                    ::core::result::Result::Ok(#put)
                })()
                .map(|__handle| #private::js_sys::Uint8Array::from(&__handle[..]))
                .map_err(|__error| #rejected)
            }
        };
    })
}

/// The wasm function `<svc>__<T>__field_<name>` that answers a handle of a
/// clone of the field, and the bounds the field's type needs.
pub(crate) fn field_class(service: &str, field: &ObjectField) -> syn::Result<TokenStream> {
    let js = export_name(service, &field.ty, &format!("field_{}", field.name))
        .map_err(|error| named(&error))?;
    let ty = format_ident!("{}", field.ty);
    let of = format_ident!("{}", field.of);
    let name = format_ident!("{}", field.name);
    let private = private();
    let put = object_put(&field.of);
    let rejected = rejection(&quote!(&__error));
    Ok(quote! {
        const _: fn() = || {
            fn cloned_object<T: ::api_bones_sdk::ObjectType + ::core::clone::Clone>() {}
            cloned_object::<#of>();
        };
        #[cfg(all(target_arch = "wasm32", feature = "wasm"))]
        const _: () = {
            use #private::wasm_bindgen;

            #[wasm_bindgen::prelude::wasm_bindgen(js_name = #js)]
            pub fn held_field(
                __handle: #private::js_sys::Uint8Array,
            ) -> ::core::result::Result<#private::js_sys::Uint8Array, wasm_bindgen::JsValue> {
                (|| -> ::core::result::Result<_, ::api_bones_sdk::Error> {
                    let __object = #private::object_get::<#ty>(&__handle.to_vec())?;
                    let __out = ::core::clone::Clone::clone(&__object.#name);
                    ::core::result::Result::Ok(#put)
                })()
                .map(|__handle| #private::js_sys::Uint8Array::from(&__handle[..]))
                .map_err(|__error| #rejected)
            }
        };
    })
}

/// What the expansion of one export needs to know.
struct Shell<'a> {
    service: &'a str,
    client: &'a Client,
    home: &'a Home<'a>,
    class_ident: &'a syn::Ident,
    class: &'a str,
    export: &'a Export,
    function: &'a Member,
}

/// What the constructor of a client does with its options message: the
/// statement or argument that carries it, and the guard that proves the
/// message type.
fn options_of(client: &Client) -> syn::Result<(TokenStream, TokenStream, TokenStream)> {
    let private = private();
    Ok(match &client.options {
        None => (
            quote!(#private::no_options(&__options)?;),
            TokenStream::new(),
            TokenStream::new(),
        ),
        Some(message) => (
            TokenStream::new(),
            quote!(, #private::decode_options(&__options)?),
            guard(&TokenStream::new(), message)?,
        ),
    })
}

/// The class of one client: its struct and, per home, its constructor and
/// static exports.
fn class_items_of(
    home: &Home<'_>,
    client: &Client,
    class: &str,
    new_js: &str,
) -> syn::Result<TokenStream> {
    let class_ident = format_ident!("ApiBonesJs{}", client.ty);
    let struct_attr = struct_attr(class);
    let impl_attr = impl_attr(class);
    let private = private();
    let method = method_attr();
    let (options, options_arg, options_guard) = options_of(client)?;
    Ok(match home {
        // An object has no constructor: its class carries statics that take
        // the handle of the object first, and the one that frees a handle.
        Home::Impl(self_ty) if client.object => {
            let rejected = rejection(&quote!(&__error));
            let ty = format_ident!("{}", client.ty);
            quote! {
                #[derive(::core::default::Default)]
                #struct_attr
                pub struct #class_ident {}

                #impl_attr
                impl #class_ident {
                    #[#method(js_name = "__api_bones_sdk_free")]
                    pub fn free_js(
                        handle: #private::js_sys::Uint8Array,
                    ) -> ::core::result::Result<(), #private::wasm_bindgen::JsValue> {
                        const _: fn() = || {
                            fn object<T: ::api_bones_sdk::ObjectType>() {}
                            object::<#self_ty>();
                            object::<#ty>();
                        };
                        #private::object_free(&handle.to_vec()).map_err(|__error| #rejected)
                    }
                }
            }
        }
        Home::Impl(self_ty) => {
            let rejected = rejection(&quote!(&__error));
            let build_info = uint8(&quote! {
                #private::encode_build_info(
                    ::core::env!("CARGO_PKG_NAME"),
                    ::core::env!("CARGO_PKG_VERSION"),
                )
            });
            quote! {
                #options_guard

                #struct_attr
                pub struct #class_ident {
                    inner: ::std::sync::Arc<#self_ty>,
                }

                #impl_attr
                impl #class_ident {
                    #[#method(js_name = #new_js)]
                    pub fn new_js(
                        base_url: ::std::string::String,
                        host: #private::wasm_bindgen::JsValue,
                        options: #private::js_sys::Uint8Array,
                        wrapper: u32,
                        runtime: u32,
                    ) -> ::core::result::Result<Self, #private::wasm_bindgen::JsValue> {
                        (|| -> ::core::result::Result<#self_ty, ::api_bones_sdk::Error> {
                            #private::check_boundary(wrapper, runtime)?;
                            let __options = options.to_vec();
                            #options
                            #private::stamp_core(&host, ::core::env!("CARGO_PKG_VERSION"));
                            <#self_ty>::from_host(base_url, host #options_arg)
                                .map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)
                        })()
                        .map(|__client| Self { inner: ::std::sync::Arc::new(__client) })
                        .map_err(|__error| #rejected)
                    }

                    #[#method(js_name = "__api_bones_sdk_boundary")]
                    pub fn boundary_js() -> u32 {
                        ::api_bones_sdk::BOUNDARY
                    }

                    #[#method(js_name = "__api_bones_sdk_build_info")]
                    pub fn build_info_js() -> #private::js_sys::Uint8Array {
                        #build_info
                    }
                }
            }
        }
        // A module has no instance: its class only carries the static exports,
        // and the `Default` derive is the one place the empty struct is built.
        Home::Module(_) => quote! {
            #[derive(::core::default::Default)]
            #struct_attr
            pub struct #class_ident {}
        },
    })
}

/// The wasm items of one client: its class, its constructor, boundary version
/// and build info, and the methods and handle classes of its exports.
///
/// They sit in one anonymous block that imports the `wasm_bindgen` the SDK
/// re-exports, so the plain `wasm_bindgen::` paths the wasm-bindgen expansions
/// emit resolve in a consumer without a direct dependency. A block, unlike a
/// module, leaves `self::` and `super::` meaning what they mean at the call
/// site, and one block per client keeps two clients of a module apart.
pub(crate) fn expand(
    service: &str,
    client: &Client,
    home: &Home<'_>,
    functions: &[Member],
) -> syn::Result<TokenStream> {
    expand_with(service, client, home, functions, &Extras::default())
}

/// [`expand`] for a client that is `shared` or has constructors: the share
/// export of a shared class, and the static of each constructor, gated by its
/// own features.
pub(crate) fn expand_with(
    service: &str,
    client: &Client,
    home: &Home<'_>,
    functions: &[Member],
    extras: &Extras<'_>,
) -> syn::Result<TokenStream> {
    let new_js = export_name(service, &client.ty, "new").map_err(|error| named(&error))?;
    let class = new_js.trim_end_matches("__new").to_owned();
    let class_ident = format_ident!("ApiBonesJs{}", client.ty);
    let mut all = BTreeSet::new();
    all.extend(gate_features(&client.surface, "")[..2].iter().cloned());
    let mut methods = Vec::new();
    for (export, function) in client.exports.iter().zip(functions) {
        all.extend(export.glue_features(&client.surface));
        let shell = Shell {
            service,
            client,
            home,
            class_ident: &class_ident,
            class: &class,
            export,
            function,
        };
        methods.push(shell.expand()?);
    }
    for opened in extras.constructors {
        all.extend(opened.constructor.glue_features());
    }
    let class_gate = gate(&all);
    let class_items = class_items_of(home, client, &class, &new_js)?;
    let shared = share_class(home, &class_ident, &class, extras.shared);
    let constructors = extras
        .constructors
        .iter()
        .map(|opened| constructor_shell(service, client, home, &class_ident, &class, opened))
        .collect::<syn::Result<Vec<_>>>()?;
    let private = private();
    Ok(quote! {
        #class_gate
        const _: () = {
        use #private::wasm_bindgen;

        #class_items

        #shared

        #(#constructors)*

        #(#methods)*
        };
    })
}

/// The share export of a `shared` class: the handle of its own client, which a
/// constructor of another class opens a client over. It carries the internal
/// `__api_bones_sdk_` prefix, so no wrapper or surface names it.
fn share_class(home: &Home<'_>, class_ident: &Ident, class: &str, shared: bool) -> TokenStream {
    let Home::Impl(self_ty) = home else {
        return TokenStream::new();
    };
    if !shared {
        return TokenStream::new();
    }
    let private = private();
    let impl_attr = impl_attr(class);
    let method = method_attr();
    let rejected = rejection(&quote!(&__error));
    let array = uint8(&quote!(__handle));
    quote! {
        #impl_attr
        impl #class_ident {
            #[#method(js_name = "__api_bones_sdk_share")]
            pub fn share_js(
                &self,
            ) -> ::core::result::Result<#private::js_sys::Uint8Array, #private::wasm_bindgen::JsValue> {
                #private::object_put::<#self_ty>(::std::sync::Arc::clone(&self.inner))
                    .map(|__handle| #array)
                    .map_err(|__error| #rejected)
            }
        }
    }
}

/// The static `<svc>__<T>__<method>(handle)` of a constructor: the client
/// opened over the shared client the handle names. The argument is looked up
/// and its handle freed before anything that can fail, so a refusal never
/// leaves the handle live.
fn constructor_shell(
    service: &str,
    client: &Client,
    home: &Home<'_>,
    class_ident: &Ident,
    class: &str,
    opened: &Opened,
) -> syn::Result<TokenStream> {
    let Home::Impl(self_ty) = home else {
        return Err(named("a constructor goes on an instance `#[client]` impl"));
    };
    let method = &opened.constructor.method;
    let js = export_name(service, &client.ty, method).map_err(|error| named(&error))?;
    let gate = gate(&opened.constructor.glue_features().into_iter().collect());
    let impl_attr = impl_attr(class);
    let attr = method_attr();
    let shell = format_ident!("{}_js", method);
    let function = format_ident!("{}", method);
    let arg = &opened.arg;
    let private = private();
    let rejected = rejection(&quote!(&__error));
    Ok(quote! {
        #gate
        #impl_attr
        impl #class_ident {
            #[#attr(js_name = #js)]
            pub fn #shell(
                __handle: #private::js_sys::Uint8Array,
            ) -> ::core::result::Result<Self, #private::wasm_bindgen::JsValue> {
                (|| -> ::core::result::Result<Self, ::api_bones_sdk::Error> {
                    let __bytes = __handle.to_vec();
                    let __got = #private::object_get::<#arg>(&__bytes);
                    let __freed = #private::object_free(&__bytes);
                    let __arg = __got?;
                    __freed?;
                    ::core::result::Result::Ok(Self {
                        inner: ::std::sync::Arc::new(<#self_ty>::#function(&*__arg)),
                    })
                })()
                .map_err(|__error| #rejected)
            }
        }
    })
}

impl Shell<'_> {
    /// The `cfg` of every item the export adds.
    fn gate(&self) -> TokenStream {
        let features = self.export.glue_features(&self.client.surface);
        export_gate(&features.into_iter().collect(), self.export.gate.as_ref())
    }

    fn expand(&self) -> syn::Result<TokenStream> {
        let js = export_name(self.service, &self.client.ty, &self.export.method)
            .map_err(|error| named(&error))?;
        let gate = self.gate();
        let method = &self.function.ident;
        let impl_attr = impl_attr(self.class);
        let class_ident = self.class_ident;
        let decode = self.decode()?;
        let call_args = self.call_args();
        let parts = Parts {
            js,
            shell: match self.export.shape {
                Shape::Constant => format_ident!("{}_const_js", method.to_string().to_lowercase()),
                Shape::Method | Shape::Function => format_ident!("{}_js", method),
            },
            reads: {
                let lookups = self.lookups();
                quote! {
                    #lookups
                    #decode
                }
            },
            call: self.call(&call_args),
        };
        let (shell, extra) = if self.export.sync {
            (self.sync_shell(&parts)?, TokenStream::new())
        } else if let Return::Handle { kind, item } = &self.export.ret {
            self.handle_shell(&parts, *kind, item)?
        } else {
            (self.async_shell(&parts)?, TokenStream::new())
        };
        let guards = guards(&gate, self.messages())?;
        Ok(quote! {
            #gate
            #impl_attr
            impl #class_ident {
                #shell
            }

            #extra

            #guards
        })
    }

    /// The call of the Rust item: a method of the shared instance, an
    /// associated function or constant of the client type, or an item of the
    /// client module.
    fn call(&self, args: &[TokenStream]) -> TokenStream {
        call_of(self.home, self.function, self.export, args)
    }

    /// The messages the export's arguments and its result cross as.
    fn messages(&self) -> Vec<&Wire> {
        messages_of(self.export)
    }

    /// The statement that reads the arguments message: each parameter is bound
    /// by the name of the field it is, so the compiler checks the message
    /// against the method.
    fn decode(&self) -> syn::Result<TokenStream> {
        let private = private();
        match &self.export.args {
            Wire::Empty => Ok(quote!(#private::no_args(&__args.to_vec())?;)),
            Wire::Message(message) => {
                let path = message_path(message)?;
                if matches!(self.export.input, Input::Message(_)) {
                    return Ok(quote! {
                        let __req = #private::decode_strict::<#path>(&__args.to_vec())?;
                    });
                }
                let names = self.parameters();
                Ok(quote! {
                    let #path { #(#names,)* .. } =
                        #private::decode_strict::<#path>(&__args.to_vec())?;
                })
            }
            Wire::Wrapper(_) => Err(named(&format!(
                "export `{}`: its arguments arrive as a message of its own",
                self.export.method
            ))),
        }
    }

    /// The names of the method's typed parameters that are fields of the
    /// arguments message: an object parameter is a handle, not a field.
    fn parameters(&self) -> Vec<&syn::Ident> {
        self.function
            .params
            .iter()
            .zip(self.export.input.params())
            .filter(|(_, param)| param.is_field())
            .map(|(name, _)| name)
            .collect()
    }

    /// The shell parameters that carry the handles of the object parameters,
    /// in signature order.
    fn object_idents(&self) -> Vec<Ident> {
        self.function
            .params
            .iter()
            .zip(self.export.input.params())
            .filter(|(_, param)| param.object)
            .map(|(name, _)| format_ident!("__obj_{}", name))
            .collect()
    }

    /// The shell parameters that carry the values of the host interface
    /// parameters, in signature order.
    fn host_idents(&self) -> Vec<Ident> {
        self.function
            .params
            .iter()
            .zip(self.export.input.params())
            .filter(|(_, param)| param.host)
            .map(|(name, _)| format_ident!("__host_{}", name))
            .collect()
    }

    /// Each host interface parameter with the expression that adapts the
    /// value the host passed to the trait it borrows, or retains as an `Arc`.
    fn adapters(&self) -> Vec<(Ident, TokenStream)> {
        let private = private();
        self.function
            .host_inputs(self.export, adapter_ident)
            .map(|(name, ty, path)| {
                let shell = format_ident!("__host_{}", name);
                let adapted = quote!(#path(#private::HostInterface::new(#shell)));
                let taken = if Env::host_owned(ty).is_some() {
                    quote!(::std::sync::Arc::new(#adapted))
                } else {
                    adapted
                };
                (name.clone(), taken)
            })
            .collect()
    }

    /// The receiver and the object parameters, each with the expression that
    /// looks it up in the table of objects, in signature order.
    fn resolutions(&self) -> Vec<(Ident, TokenStream)> {
        let private = private();
        self.borrowed()
            .into_iter()
            .map(|(name, handle, ty)| {
                let lookup = quote!(#private::object_get::<#ty>(&#handle.to_vec())?);
                (name, lookup)
            })
            .collect()
    }

    /// The receiver and each object parameter: the name it is bound to, the
    /// shell parameter that carries its handle and its type.
    fn borrowed(&self) -> Vec<(Ident, Ident, TokenStream)> {
        let mut out = Vec::new();
        if self.client.object && self.export.shape == Shape::Method {
            let ty = format_ident!("{}", self.client.ty);
            out.push((
                format_ident!("__object"),
                format_ident!("__handle"),
                quote!(#ty),
            ));
        }
        for ((name, ty), _) in self
            .function
            .inputs
            .iter()
            .zip(self.export.input.params())
            .filter(|(_, param)| param.object)
        {
            let shell = format_ident!("__obj_{}", name);
            let Type::Reference(reference) = ty else {
                continue;
            };
            let elem = &reference.elem;
            out.push((name.clone(), shell, quote!(#elem)));
        }
        out
    }

    /// The check a stream makes at its first read. The first part keeps the
    /// bytes of every handle the export was given, when it is called; the
    /// second opens the opening call, looks each up again and, for a released
    /// one, drops the held clones and refuses.
    fn first_read_check(&self) -> (TokenStream, TokenStream) {
        let private = private();
        let (handles, types): (Vec<_>, Vec<_>) = self
            .borrowed()
            .into_iter()
            .map(|(_, handle, ty)| (handle, ty))
            .unzip();
        let bytes: Vec<Ident> = handles
            .iter()
            .map(|handle| format_ident!("{}_bytes", handle))
            .collect();
        let kept = quote!(#(let #bytes = #handles.to_vec();)*);
        let check = quote! {
            if let ::core::result::Result::Err(__error) =
                (|| -> ::core::result::Result<(), ::api_bones_sdk::Error> {
                    #(#private::object_get::<#types>(&#bytes)?;)*
                    ::core::result::Result::Ok(())
                })()
            {
                __release.take();
                return ::core::result::Result::Err(__error);
            }
        };
        (kept, check)
    }

    /// The statements that look the receiver and the object parameters up in
    /// the table of objects, before the arguments are read.
    fn lookups(&self) -> TokenStream {
        let mut out = TokenStream::new();
        for (name, adapter) in self.adapters() {
            out.extend(quote!(let #name = #adapter;));
        }
        for (name, lookup) in self.resolutions() {
            out.extend(quote!(let #name = #lookup;));
            if name == "__object" {
                out.extend(quote!(let __client = &*__object;));
            }
        }
        out
    }

    /// The lookups of an async export, run when the shell is called and not
    /// when its promise first runs: a handle freed after the call must not
    /// release the object the call already holds. The closure yields the
    /// objects and the async block binds them; a failed lookup rejects the
    /// promise as it did when the lookup ran inside it.
    fn resolved(&self) -> (TokenStream, TokenStream) {
        let resolutions = self.resolutions();
        if resolutions.is_empty() {
            return (TokenStream::new(), TokenStream::new());
        }
        let names: Vec<&Ident> = resolutions.iter().map(|(name, _)| name).collect();
        let lookups = resolutions.iter().map(|(_, lookup)| lookup);
        let client = if names.iter().any(|name| *name == "__object") {
            quote!(let __client = &*__object;)
        } else {
            TokenStream::new()
        };
        let hoisted = quote! {
            let __resolved = (|| -> ::core::result::Result<_, ::api_bones_sdk::Error> {
                ::core::result::Result::Ok((#(#lookups,)*))
            })();
        };
        let bound = quote! {
            let (#(#names,)*) = __resolved?;
            #client
        };
        (hoisted, bound)
    }

    /// The arguments of the call: `&name` for a reference parameter, the name
    /// otherwise; a field is bound by the decode and an object by its lookup,
    /// so every parameter is an argument. A message taken whole is `__req` or
    /// `&__req`.
    fn call_args(&self) -> Vec<TokenStream> {
        let mut args = self.written_args();
        if self.function.takes_env() {
            args.push(quote!({
                ::api_bones_sdk::__private::stamp_core(&__env, ::core::env!("CARGO_PKG_VERSION"));
                ::api_bones_sdk::call::CallEnv::from_host(__env)
            }));
        }
        args
    }

    /// The arguments of the export's own parameters.
    fn written_args(&self) -> Vec<TokenStream> {
        if let Input::Message(param) = &self.export.input {
            return vec![if param.by_ref {
                quote!(&__req)
            } else {
                quote!(__req)
            }];
        }
        self.function
            .params
            .iter()
            .zip(self.export.input.params())
            .map(|(name, param)| {
                if param.by_ref {
                    quote!(&#name)
                } else {
                    quote!(#name)
                }
            })
            .collect()
    }

    /// The type a method returns, as written.
    fn declared(&self) -> Option<&Type> {
        self.function.output.as_ref()
    }

    /// The shell of a synchronous export: the arguments in, the result out.
    fn sync_shell(&self, parts: &Parts) -> syn::Result<TokenStream> {
        let Parts {
            js,
            shell,
            reads,
            call,
        } = parts;
        let wasm_bindgen = method_attr();
        let private = private();
        let js_value = quote!(#private::wasm_bindgen::JsValue);
        let outcome = self.sync_outcome(call)?;
        let delivered = uint8(&quote!(__bytes));
        let rejected = rejection(&quote!(&__error));
        let (receiver, instance) = match self.export.shape {
            Shape::Method if self.client.object => (
                quote!(__handle: #private::js_sys::Uint8Array,),
                TokenStream::new(),
            ),
            Shape::Method => (quote!(&self,), quote!(let __client = &self.inner;)),
            Shape::Function | Shape::Constant => (TokenStream::new(), TokenStream::new()),
        };
        let objects = self.object_idents();
        let hosts = self.host_idents();
        let env = self
            .function
            .takes_env()
            .then(|| quote!(, __env: #js_value));
        let bytes = quote!(#private::js_sys::Uint8Array);
        Ok(quote! {
            #[#wasm_bindgen(js_name = #js)]
            pub fn #shell(
                #receiver
                __args: #bytes
                #(, #objects: #bytes)*
                #(, #hosts: #js_value)*
                #env
            ) -> ::core::result::Result<#private::js_sys::Uint8Array, #js_value> {
                #instance
                (|| -> ::core::result::Result<::std::vec::Vec<u8>, ::api_bones_sdk::Error> {
                    #reads
                    #outcome
                })()
                .map(|__bytes| #delivered)
                .map_err(|__error| #rejected)
            }
        })
    }

    /// The shell of an async export that resolves to one value.
    fn async_shell(&self, parts: &Parts) -> syn::Result<TokenStream> {
        let Parts {
            js, shell, call, ..
        } = parts;
        let wasm_bindgen = method_attr();
        let private = private();
        let promise = quote!(#private::js_sys::Promise);
        let free = self.export.shape == Shape::Function;
        let (mut receiver, objects) = object_params(self.client.object, &self.object_idents());
        if free {
            receiver = TokenStream::new();
        }
        let params = call_params(&receiver, &objects);
        let env = self.function.takes_env().then(|| {
            let js_value = quote!(#private::wasm_bindgen::JsValue);
            quote!(__env: #js_value)
        });
        let (resolved, bound) = self.resolved();
        let decode = self.decode()?;
        let scoped = scoped(&quote!(#bound #decode), &self.async_outcome(call)?);
        let instance = if self.client.object || free {
            TokenStream::new()
        } else {
            quote!(let __client = self.inner.clone();)
        };
        Ok(quote! {
            #[#wasm_bindgen(js_name = #js)]
            pub fn #shell(#params #env) -> #promise {
                #instance
                #resolved
                #private::promise(__signal, #scoped)
            }
        })
    }

    /// The shell of an export that returns a handle, and the handle's class.
    fn handle_shell(
        &self,
        parts: &Parts,
        kind: HandleKind,
        wire: &Wire,
    ) -> syn::Result<(TokenStream, TokenStream)> {
        let Parts {
            js,
            shell,
            reads,
            call,
        } = parts;
        let wasm_bindgen = method_attr();
        let private = private();
        let objects = self.object_idents();
        let holds_objects = self.client.object || !objects.is_empty();
        if holds_objects && kind != HandleKind::Stream {
            return Err(named(
                "an export of an object, or one that takes an object, exports no list or batch handle: it answers a message, a scalar, an object or a stream",
            ));
        }
        let params = async_params(self.client.object, &objects);
        let item = self.handle_item(wire)?;
        let handle_items = self.handle_class(kind, &item, wire, js);
        let handle_ident = self.handle_ident();
        if kind == HandleKind::List {
            return Ok((list_shell(parts, &handle_ident), handle_items));
        }
        // A batch export is a plain `fn` that returns its handle; a stream
        // export awaits the call that opens the stream.
        let body = if kind.is_async() {
            quote!(::core::result::Result::Ok(#call.await))
        } else {
            quote!(::core::result::Result::Ok(#call))
        };
        if !holds_objects {
            let scoped = scoped(reads, &body);
            let shell = quote! {
                #[#wasm_bindgen(js_name = #js)]
                pub fn #shell(#params) -> #handle_ident {
                    let __client = self.inner.clone();
                    let __lazy = #private::Lazy::new(#scoped);
                    let __cancel = __lazy.clone();
                    #private::on_abort(&__signal, move || __cancel.cancel());
                    #handle_ident { inner: __lazy }
                }
            };
            return Ok((shell, handle_items));
        }
        // The objects are resolved when the shell is called, so a handle
        // freed afterwards leaves them alive, and the stream keeps a clone of
        // each for as long as it lives: it holds the object, not the client.
        // The first read looks the handles up once more, so a stream whose
        // object was released before it never opens.
        let (resolved, bound) = self.resolved();
        let (kept, check) = self.first_read_check();
        let decode = self.decode()?;
        let scoped = scoped(&quote!(#check #bound #decode), &body);
        let slot = held_type();
        let instance = if self.client.object {
            TokenStream::new()
        } else {
            quote!(let __client = self.inner.clone();)
        };
        let shell = quote! {
            #[#wasm_bindgen(js_name = #js)]
            pub fn #shell(#params) -> #handle_ident {
                #instance
                #resolved
                let __held: ::std::boxed::Box<dyn ::core::any::Any> =
                    ::std::boxed::Box::new(__resolved.as_ref().ok().cloned());
                let __held: #slot = ::std::rc::Rc::new(::core::cell::Cell::new(
                    ::core::option::Option::Some(__held),
                ));
                let __release = ::std::rc::Rc::clone(&__held);
                #kept
                let __lazy = #private::Lazy::new(#scoped);
                let __cancel = __lazy.clone();
                #private::on_abort(&__signal, move || __cancel.cancel());
                #handle_ident { inner: __lazy, _held: __held }
            }
        };
        Ok((shell, handle_items))
    }

    fn sync_outcome(&self, call: &TokenStream) -> syn::Result<TokenStream> {
        sync_outcome_of(self.export, call)
    }

    /// The Rust item type a handle export yields, and what it crosses as.
    fn handle_item(&self, wire: &Wire) -> syn::Result<Type> {
        if matches!(wire, Wire::Empty) {
            return Err(named("a handle yields a message or a scalar"));
        }
        let output = self.declared().and_then(|ty| head(ty).1.into_iter().next());
        output.ok_or_else(|| named("a handle yields one type"))
    }

    /// The body of the async block of a promise export.
    fn async_outcome(&self, call: &TokenStream) -> syn::Result<TokenStream> {
        let bytes = match &self.export.ret {
            Return::Result { ok, .. } => encode(ok, &quote!(&__out)),
            Return::Object { name, .. } => object_put(name),
            Return::Handle { .. } | Return::Unit | Return::Value(_) | Return::Optional(_) => {
                return Err(named("an async export returns Result<T, E> or a handle"));
            }
        };
        let delivered = js_bytes(&quote!(__bytes));
        Ok(quote! {
            let __out = #call
                .await
                .map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)?;
            let __bytes: ::std::vec::Vec<u8> = #bytes;
            ::core::result::Result::Ok(#delivered)
        })
    }

    fn handle_ident(&self) -> syn::Ident {
        format_ident!(
            "ApiBonesJs{}{}Handle",
            self.client.ty,
            upper_camel(&self.export.method)
        )
    }

    /// The class a handle export returns: `next()`, `cancel()`, `span()`.
    fn handle_class(&self, kind: HandleKind, item: &Type, wire: &Wire, js: &str) -> TokenStream {
        let private = private();
        let js_value = quote!(#private::wasm_bindgen::JsValue);
        let wasm_bindgen = method_attr();
        let ident = self.handle_ident();
        let class = format!("{js}__Handle");
        let struct_attr = struct_attr(&class);
        let impl_attr = impl_attr(&class);
        let kind_ident = format_ident!("{}", kind.type_name());
        let gate = self.gate();
        let each = encode(wire, &quote!(__item));
        let delivered = js_bytes(&quote!(__bytes));
        let next = match kind {
            HandleKind::List => {
                let encoded = quote!(#private::encode_page(&__page, |__item| #each));
                let class = ListClass {
                    ident,
                    item,
                    encoded,
                    gate,
                    struct_attr,
                    impl_attr,
                };
                return class.tokens();
            }
            HandleKind::Stream => encode(wire, &quote!(&__page)),
            HandleKind::Batch => quote! {
                #private::encode_batch_chunk(&__page, |__item| #each)
            },
        };
        let held = (self.client.object || !self.object_idents().is_empty()).then(|| {
            let slot = held_type();
            quote! {
                _held: #slot,
            }
        });
        quote! {
            #gate
            #struct_attr
            pub struct #ident {
                inner: #private::Lazy<::api_bones_sdk::#kind_ident<#item>>,
                #held
            }

            #gate
            #impl_attr
            impl #ident {
                #[#wasm_bindgen(js_name = "next")]
                pub fn next_js(&self) -> #private::js_sys::Promise {
                    let __lazy = self.inner.clone();
                    #private::promise(
                        ::core::option::Option::None,
                        async move {
                            let ::core::option::Option::Some(__handle) = __lazy.open().await? else {
                                return ::core::result::Result::Ok(#js_value::UNDEFINED);
                            };
                            match __handle.next().await? {
                                ::core::option::Option::None => {
                                    ::core::result::Result::Ok(#js_value::UNDEFINED)
                                }
                                ::core::option::Option::Some(__page) => {
                                    let __bytes: ::std::vec::Vec<u8> = { #next };
                                    ::core::result::Result::Ok(#delivered)
                                }
                            }
                        },
                    )
                }

                #[#wasm_bindgen(js_name = "cancel")]
                pub fn cancel_js(&self) {
                    self.inner.cancel();
                }

                #[#wasm_bindgen(js_name = "span")]
                pub fn span_js(&self) -> ::core::option::Option<::std::string::String> {
                    self.inner.span()
                }
            }
        }
    }
}

/// The type of the slot a stream keeps its objects in, shared with the
/// opening call so a refused first read empties it.
fn held_type() -> TokenStream {
    quote! {
        ::std::rc::Rc<::core::cell::Cell<::core::option::Option<::std::boxed::Box<dyn ::core::any::Any>>>>
    }
}

/// The shell of a list export: the call is made now, under the caller's trace
/// fields, and the class keeps the list.
fn list_shell(parts: &Parts, handle: &syn::Ident) -> TokenStream {
    let Parts {
        js,
        shell,
        reads,
        call,
    } = parts;
    let wasm_bindgen = method_attr();
    let private = private();
    let params = async_params(false, &[]);
    quote! {
        #[#wasm_bindgen(js_name = #js)]
        pub fn #shell(#params) -> #handle {
            let __client = self.inner.clone();
            let __list = #private::open_list(&__signal, || {
                ::api_bones_sdk::CallCtx::with(
                    ::api_bones_sdk::CallCtx {
                        traceparent: __traceparent,
                        tracestate: __tracestate,
                        baggage: __baggage,
                        prefetch: ::core::option::Option::None,
                    },
                    || -> ::core::result::Result<_, ::api_bones_sdk::Error> {
                        #reads
                        ::core::result::Result::Ok(#call)
                    },
                )
            });
            #handle { inner: __list }
        }
    }
}

/// The class a list export returns. Each member is the core's own operation on
/// the kept list.
struct ListClass<'a> {
    ident: syn::Ident,
    item: &'a Type,
    /// The `bones.sdk.v1.Page` bytes of the page bound to `__page`.
    encoded: TokenStream,
    gate: TokenStream,
    struct_attr: TokenStream,
    impl_attr: TokenStream,
}

impl ListClass<'_> {
    fn tokens(self) -> TokenStream {
        let Self {
            ident,
            item,
            encoded,
            gate,
            struct_attr,
            impl_attr,
        } = self;
        let private = private();
        let js_value = quote!(#private::wasm_bindgen::JsValue);
        let wasm_bindgen = method_attr();
        let delivered = js_bytes(&quote!(__bytes));
        let page = quote! {
            let __bytes: ::std::vec::Vec<u8> = #encoded;
            ::core::result::Result::Ok(#delivered)
        };
        quote! {
            #gate
            #struct_attr
            pub struct #ident {
                inner: ::std::rc::Rc<::api_bones_sdk::ListCall<#item>>,
            }

            #gate
            #impl_attr
            impl #ident {
                #[#wasm_bindgen(js_name = "next")]
                pub fn next_js(&self) -> #private::js_sys::Promise {
                    let __list = self.inner.clone();
                    #private::promise_started(async move {
                        match __list.next().await? {
                            ::core::option::Option::None => {
                                ::core::result::Result::Ok(#js_value::UNDEFINED)
                            }
                            ::core::option::Option::Some(__page) => { #page }
                        }
                    })
                }

                #[#wasm_bindgen(js_name = "firstPage")]
                pub fn first_page_js(&self) -> #private::js_sys::Promise {
                    let __list = self.inner.clone();
                    #private::promise_started(async move {
                        let __page = __list.first_page().await?;
                        #page
                    })
                }

                #[#wasm_bindgen(js_name = "setPrefetch")]
                pub fn set_prefetch_js(&self, pages: u8) {
                    self.inner.set_prefetch(pages);
                }

                #[#wasm_bindgen(js_name = "resumeAt")]
                pub fn resume_at_js(&self, cursor: ::std::string::String) {
                    self.inner.set_resume_at(cursor);
                }

                #[#wasm_bindgen(js_name = "cancel")]
                pub fn cancel_js(&self) {
                    self.inner.cancel();
                }

                #[#wasm_bindgen(js_name = "leave")]
                pub fn leave_js(&self) {
                    #private::leave(&self.inner);
                }

                #[#wasm_bindgen(js_name = "span")]
                pub fn span_js(&self) -> ::core::option::Option<::std::string::String> {
                    self.inner.span()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use api_bones_sdk_model::Model;
    use quote::ToTokens;
    use syn::ImplItemFn;

    use super::*;
    use crate::common::{expand_first_impl, flat};

    const SOURCE: &str = crate::common::numbers_client!(
        "(&self, limit: u32, since: Option<SystemTime>)",
        r#"#[export(surface = "connect-batch")]"#,
        r#"
            #[export]
            pub async fn clear(&self) -> Result<(), Error> { body() }"#,
        r#"
            #[export(sync, args = generated::contract::v1::ParseRequest)]
            pub fn parse(&self, text: String) -> Result<generated::contract::sdk::v1::Number, Error> { body() }
        }
    "#
    );

    fn built(service: &str) -> syn::Result<TokenStream> {
        built_from(SOURCE, service)
    }

    fn built_from(source: &str, service: &str) -> syn::Result<TokenStream> {
        expanded(source, service, |_| {})
    }

    /// Expands the first impl of `source` after `change` edits its model's first
    /// client, for shapes the model itself never produces.
    fn expanded(
        source: &str,
        service: &str,
        change: impl FnOnce(&mut Client),
    ) -> syn::Result<TokenStream> {
        expand_first_impl(source, change, |client, home, functions| {
            expand(service, client, home, functions)
        })
    }

    fn text() -> String {
        flat(&built("api-bones").expect("expanded"))
    }

    #[test]
    fn the_glue_of_a_gated_export_compiles_only_with_its_own_feature() {
        let features = BTreeSet::from(["sdk-all".to_owned()]);
        let own = "seed".to_owned();
        let gated = export_gate(&features, Some(&own)).to_string();
        let expected = quote!(
            #[cfg(all(target_arch = "wasm32", any(feature = "sdk-all"), feature = "seed"))]
        );
        assert_eq!(gated, expected.to_string());
        assert!(!export_gate(&features, None).to_string().contains("seed"));
    }

    #[test]
    fn the_expansion_is_valid_rust() {
        syn::parse2::<syn::File>(built("api-bones").expect("expanded")).expect("a file");
    }

    #[test]
    fn only_a_shared_class_exports_its_handle() {
        let shared = crate::common::expand_opened(true);
        assert!(
            shared.contains("js_name=\"__api_bones_sdk_share\")]pubfnshare_js(&self,)"),
            "{shared}"
        );
        assert!(
            shared.contains("object_put::<SessionClient>(::std::sync::Arc::clone(&self.inner))"),
            "{shared}"
        );
        let target = crate::common::expand_opened(false);
        assert!(!target.contains("__api_bones_sdk_share"), "{target}");
        let plain = text();
        assert!(!plain.contains("__api_bones_sdk_share"), "{plain}");
    }

    #[test]
    fn a_constructor_looks_up_and_frees_the_handle_before_anything_can_fail() {
        let target = crate::common::expand_opened(false);
        assert!(
            target.contains(
                "js_name=\"svc__AccessClient__over_session\")]pubfnover_session_js(__handle:"
            ),
            "{target}"
        );
        let got = target.find("object_get::<crate::session::SessionClient>(&__bytes)");
        let freed = target.find("object_free(&__bytes)");
        let used = target.find("let__arg=__got?;");
        let build = target.find("<AccessClient>::over_session(&*__arg)");
        assert!(got < freed && freed < used && used < build, "{target}");
        assert!(target.contains("__freed?;"), "{target}");
        assert!(target.contains("Result<Self,"), "{target}");
    }

    #[test]
    fn a_constructor_throws_the_call_error_of_a_released_or_foreign_handle_as_bytes() {
        // `object_get` answers `HANDLE_RELEASED` for an empty, released or
        // mistyped handle and `HANDLE_FOREIGN` for a handle of another module
        // instance; the shell lets either leave through `?` and throws it as
        // `CallError` bytes, never as a raw `JsValue` string.
        let target = crate::common::expand_opened(false);
        assert!(target.contains("let__arg=__got?;"), "{target}");
        assert!(
            target.contains("})().map_err(|__error|::api_bones_sdk::__private::wasm_bindgen::JsValue::from(::api_bones_sdk::__private::js_sys::Uint8Array::from(::api_bones_sdk::__private::encode_call_error(&__error).as_slice())))"),
            "{target}"
        );
        assert!(!target.contains("JsValue::from_str"), "{target}");
    }

    #[test]
    fn a_constructor_compiles_only_with_its_own_features_and_widens_the_class_gate() {
        let target = crate::common::expand_opened(false);
        let head = &target[..target.find("pubfnover_session_js(").expect("the shell")];
        let gate = &head[head.rfind("#[cfg(all(target_arch").expect("a gate")..];
        assert!(
            gate.starts_with(
                "#[cfg(all(target_arch=\"wasm32\",any(feature=\"sdk-all\",feature=\"sdk-m-over_session\",feature=\"sdk-opened\")))]"
            ),
            "{gate}"
        );
        let class = &target[..target.find("constfn()").unwrap_or(target.len())];
        assert!(class.contains("feature=\"sdk-opened\""), "{class}");
        assert!(class.contains("feature=\"sdk-m-over_session\""), "{class}");
        let label = &target[..target.find("pubfnlabel_js(").expect("label")];
        assert!(
            !label[label.rfind("#[cfg(all(target_arch").expect("a gate")..]
                .starts_with("#[cfg(all(target_arch=\"wasm32\",any(feature=\"sdk-all\",feature=\"sdk-m-over_session\""),
            "{label}"
        );
    }

    #[test]
    fn a_constructor_outside_an_instance_impl_is_refused() {
        let client = api_bones_sdk_model::Model::from_source(
            "#[client(surface = \"s\")] impl C { #[export(sync)] pub fn a(&self) {} }",
        )
        .expect("a model")
        .clients
        .remove(0);
        let opened = Opened {
            constructor: api_bones_sdk_model::Constructor {
                target: "C".to_owned(),
                method: "over".to_owned(),
                arg: "A".to_owned(),
                surface: "s".to_owned(),
            },
            arg: syn::parse_quote!(A),
        };
        let module = format_ident!("m");
        let ident = format_ident!("ApiBonesJsC");
        let error = constructor_shell(
            "api-bones",
            &client,
            &Home::Module(&module),
            &ident,
            "x",
            &opened,
        )
        .expect_err("a module has no instance");
        assert!(error.to_string().contains("instance"), "{error}");
        assert_eq!(
            share_class(&Home::Module(&module), &ident, "x", true).to_string(),
            ""
        );
    }

    /// Takes the attribute named `name` off `attrs`, as the compiler does
    /// before it hands an item to an attribute macro, and returns its
    /// arguments.
    fn take_wasm_bindgen(attrs: &mut Vec<syn::Attribute>, name: &str) -> TokenStream {
        let at = attrs
            .iter()
            .position(|attr| {
                attr.path()
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == name)
            })
            .expect("the attribute");
        attrs
            .remove(at)
            .meta
            .require_list()
            .expect("a list")
            .tokens
            .clone()
    }

    /// Whether `text` names `wasm_bindgen` with a path of its own, the way the
    /// wasm-bindgen expansions do when they emit their default path.
    fn has_plain_path(text: &str) -> bool {
        text.match_indices("wasm_bindgen::").any(|(at, _)| {
            at == 0
                || !matches!(
                    text.as_bytes()[at - 1],
                    b':' | b'_' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9'
                )
        })
    }

    /// The struct of a client through the wasm-bindgen struct expansion.
    fn expand_struct(item: &syn::ItemStruct) -> String {
        let mut item = item.clone();
        let attr = take_wasm_bindgen(&mut item.attrs, "wasm_bindgen");
        item.attrs.clear();
        flat(
            &wasm_bindgen_macro_support::expand(attr, item.to_token_stream())
                .expect("a struct expansion"),
        )
    }

    /// The impl of a client through the wasm-bindgen impl expansion, then each
    /// of its methods through the class marker expansion the compiler runs on
    /// it. Returns the number of methods and whether their expansions emit a plain
    /// `wasm_bindgen::` path.
    fn expand_impl(item: &syn::ItemImpl) -> (usize, bool) {
        let mut item = item.clone();
        let attr = take_wasm_bindgen(&mut item.attrs, "wasm_bindgen");
        item.attrs.clear();
        let out = wasm_bindgen_macro_support::expand(attr, item.to_token_stream())
            .expect("an impl expansion");
        let text = flat(&out);
        assert!(
            !text.contains("letwasm_bindgen:()"),
            "an option the impl expansion ignores: {text}"
        );
        let file = syn::parse2::<syn::File>(out).expect("items");
        let [syn::Item::Impl(expanded), syn::Item::Const(section)] = file.items.as_slice() else {
            panic!("an impl and its custom section: {text}");
        };
        assert_eq!(section.ident, "_", "{text}");
        let mut methods = 0;
        let mut plain = false;
        for member in expanded.items.iter().cloned() {
            let syn::ImplItem::Fn(mut function) = member else {
                panic!("a method");
            };
            let marker = take_wasm_bindgen(&mut function.attrs, "__wasm_bindgen_class_marker");
            let out =
                wasm_bindgen_macro_support::expand_class_marker(marker, function.to_token_stream())
                    .expect("a method expansion");
            let text = flat(&out);
            let method = syn::parse2::<ImplItemFn>(out).expect("a method");
            assert_eq!(method.attrs.len(), 0, "{}: {text}", method.sig.ident);
            plain |= has_plain_path(&text);
            methods += 1;
        }
        (methods, plain)
    }

    /// The expansion of a client in a consumer with no wasm-bindgen
    /// dependency, run through the real wasm-bindgen expanders. It does not
    /// resolve names or type-check for wasm32; the `ts` CI lane does that.
    #[test]
    fn a_client_expands_through_wasm_bindgen_without_a_direct_dependency() {
        let file = syn::parse2::<syn::File>(built("api-bones").expect("expanded")).expect("a file");
        let [syn::Item::Const(block)] = file.items.as_slice() else {
            panic!("a client is one item: {} items", file.items.len());
        };
        assert_eq!(block.ident, "_");
        let syn::Expr::Block(block) = &*block.expr else {
            panic!("a client is a block");
        };
        let [syn::Stmt::Item(import), items @ ..] = block.block.stmts.as_slice() else {
            panic!("a client opens with its import");
        };
        assert_eq!(
            flat(&import.to_token_stream()),
            "use::api_bones_sdk::__private::wasm_bindgen;"
        );

        let mut structs = 0;
        let mut methods = 0;
        let mut plain = false;
        for stmt in items {
            let syn::Stmt::Item(item) = stmt else {
                panic!("a block of items");
            };
            match item {
                syn::Item::Const(guard) => assert_eq!(guard.ident, "_"),
                syn::Item::Struct(item) => {
                    let out = expand_struct(item);
                    assert!(
                        out.starts_with(
                            "#[derive(::api_bones_sdk::__private::wasm_bindgen::__rt::BindgenedStruct)]"
                        ),
                        "{out}"
                    );
                    structs += 1;
                }
                syn::Item::Impl(item) => {
                    let (count, emitted) = expand_impl(item);
                    methods += count;
                    plain |= emitted;
                }
                other => panic!("an item: {}", flat(&other.to_token_stream())),
            }
        }
        assert!(structs > 0, "no class struct expanded");
        assert!(methods > 0, "no class method expanded");
        assert!(plain, "the import is needed by no expansion");
    }

    #[test]
    fn a_client_is_a_class_named_by_service_and_type() {
        let text = text();
        assert!(
            text.contains("js_name=\"api_bones__NumbersClient\""),
            "{text}"
        );
        assert!(
            text.contains("js_class=\"api_bones__NumbersClient\""),
            "{text}"
        );
        assert!(
            text.contains(
                "pubstructApiBonesJsNumbersClient{inner:::std::sync::Arc<NumbersClient>,}"
            ),
            "{text}"
        );
        assert!(
            text.contains("js_name=\"api_bones__NumbersClient__new\""),
            "{text}"
        );
        assert!(
            text.contains("pubfnnew_js(base_url:::std::string::String,host:::api_bones_sdk::__private::wasm_bindgen::JsValue,options:::api_bones_sdk::__private::js_sys::Uint8Array,wrapper:u32,runtime:u32,)->::core::result::Result<Self,::api_bones_sdk::__private::wasm_bindgen::JsValue>"),
            "{text}"
        );
    }

    #[test]
    fn a_constructor_refuses_a_stale_boundary_then_throws_the_call_error_bytes() {
        let text = text();
        assert!(text.contains("(||->::core::result::Result<NumbersClient,::api_bones_sdk::Error>{::api_bones_sdk::__private::check_boundary(wrapper,runtime)?;let__options=options.to_vec();::api_bones_sdk::__private::no_options(&__options)?;::api_bones_sdk::__private::stamp_core(&host,::core::env!(\"CARGO_PKG_VERSION\"));<NumbersClient>::from_host(base_url,host).map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)})().map(|__client|Self{inner:::std::sync::Arc::new(__client)}).map_err(|__error|::api_bones_sdk::__private::wasm_bindgen::JsValue::from(::api_bones_sdk::__private::js_sys::Uint8Array::from(::api_bones_sdk::__private::encode_call_error(&__error).as_slice())))"), "{text}");
        assert!(!text.contains("to_json"), "{text}");
    }

    #[test]
    fn the_options_of_from_host_are_one_message_decoded_from_the_options_bytes() {
        let source = r#"
            #[client(surface = "s")]
            impl NumbersClient {
                pub fn from_host(
                    base_url: String,
                    host: JsValue,
                    options: generated::contract::v1::ClientOptions,
                ) -> Result<Self, Error> { body() }
                #[export]
                pub async fn clear(&self) -> Result<(), Error> { body() }
            }
        "#;
        let text = flat(&built_from(source, "api-bones").expect("expanded"));
        assert!(
            text.contains("<NumbersClient>::from_host(base_url,host,::api_bones_sdk::__private::decode_options(&__options)?)"),
            "{text}"
        );
        assert!(!text.contains("no_options"), "{text}");
        assert!(
            text.contains("const_:()=::core::assert!(::api_bones_sdk::__private::same_name(<generated::contract::v1::ClientOptionsas::api_bones_sdk::__private::MessageName>::FULL_NAME,\"contract.v1.ClientOptions\"),"),
            "{text}"
        );
    }

    #[test]
    fn an_export_that_takes_an_env_states_its_crate_as_the_core_of_the_sdk() {
        // `CallEnv` is a parameter of free exports only, so the client is a module.
        let text = flat(&crate::client::expand_for(
            Ok("api-bones".to_owned()),
            quote!(surface = "s", proto = generated::contract::sdk::v1),
            "mod numbers {
                #[export]
                pub async fn ask(env: CallEnv) -> Result<generated::contract::sdk::v1::Number, Error> { body() }
            }"
            .parse()
            .expect("tokens"),
        ));
        assert!(
            text.contains("{::api_bones_sdk::__private::stamp_core(&__env,::core::env!(\"CARGO_PKG_VERSION\"));::api_bones_sdk::call::CallEnv::from_host(__env)}"),
            "{text}"
        );
    }

    #[test]
    fn a_message_path_that_does_not_parse_is_refused_by_the_expansion() {
        let file: syn::File = syn::parse_str("impl C {}").expect("a file");
        let syn::Item::Impl(item) = &file.items[0] else {
            return;
        };
        let client = Client {
            ty: "C".to_owned(),
            module: false,
            object: false,
            surface: "s".to_owned(),
            proto: None,
            exports: Vec::new(),
            options: Some(ProtoRef {
                path: "not a path!".to_owned(),
                full_name: "a.B".to_owned(),
            }),
        };
        expand("svc", &client, &Home::Impl(&item.self_ty), &[]).expect_err("refused");
    }

    #[test]
    fn the_class_reports_its_boundary_version_and_build_info() {
        let text = text();
        assert!(
            text.contains("js_name=\"__api_bones_sdk_boundary\""),
            "{text}"
        );
        assert!(
            text.contains("pubfnboundary_js()->u32{::api_bones_sdk::BOUNDARY}"),
            "{text}"
        );
        assert!(
            text.contains("js_name=\"__api_bones_sdk_build_info\""),
            "{text}"
        );
        assert!(
            text.contains("pubfnbuild_info_js()->::api_bones_sdk::__private::js_sys::Uint8Array{::api_bones_sdk::__private::js_sys::Uint8Array::from(::api_bones_sdk::__private::encode_build_info(::core::env!(\"CARGO_PKG_NAME\"),::core::env!(\"CARGO_PKG_VERSION\"),).as_slice())}"),
            "{text}"
        );
    }

    #[test]
    fn every_export_is_gated_by_its_three_features_on_wasm32() {
        let text = text();
        assert!(
            text.contains("#[cfg(all(target_arch=\"wasm32\",any(feature=\"sdk-all\",feature=\"sdk-connect-pagination\",feature=\"sdk-m-list\")))]"),
            "{text}"
        );
        assert!(
            text.contains("feature=\"sdk-connect-batch\",feature=\"sdk-m-get\""),
            "{text}"
        );
    }

    #[test]
    fn the_class_is_gated_by_every_feature_of_its_exports() {
        let text = text();
        assert!(text.contains("feature=\"sdk-all\",feature=\"sdk-connect-batch\",feature=\"sdk-connect-pagination\",feature=\"sdk-m-check\""), "{text}");
    }

    #[test]
    fn an_async_export_runs_under_the_callers_trace_context_and_abort_signal() {
        let text = text();
        assert!(
            text.contains("js_name=\"api_bones__NumbersClient__get\""),
            "{text}"
        );
        assert!(text.contains("pubfnget_js(&self,__args:::api_bones_sdk::__private::js_sys::Uint8Array,__traceparent:::core::option::Option<::std::string::String>,__tracestate:::core::option::Option<::std::string::String>,__baggage:::core::option::Option<::std::string::String>,__signal:::core::option::Option<::api_bones_sdk::__private::web_sys::AbortSignal>,)->::api_bones_sdk::__private::js_sys::Promise"), "{text}");
        assert!(text.contains("::api_bones_sdk::__private::promise(__signal,::api_bones_sdk::CallCtx::scope(::api_bones_sdk::CallCtx{traceparent:__traceparent,tracestate:__tracestate,baggage:__baggage,prefetch:::core::option::Option::None,}"), "{text}");
    }

    #[test]
    fn arguments_are_the_fields_of_one_declared_message_bound_by_name() {
        let text = text();
        assert!(text.contains("letgenerated::contract::sdk::v1::ListArgs{limit,since,..}=::api_bones_sdk::__private::decode_strict::<generated::contract::sdk::v1::ListArgs>(&__args.to_vec())?;"), "{text}");
        assert!(text.contains("__client.list(limit,since)"), "{text}");
        assert!(
            text.contains("letgenerated::contract::sdk::v1::GetAllArgs{ids,..}="),
            "{text}"
        );
        assert!(!text.contains("Args::parse"), "{text}");
        assert!(!text.contains("scalar::<"), "{text}");
    }

    #[test]
    fn a_reference_parameter_is_passed_by_reference() {
        let text = text();
        assert!(
            text.contains("letgenerated::contract::sdk::v1::LabelArgs{kind,..}="),
            "{text}"
        );
        assert!(text.contains("__client.label(&kind)"), "{text}");
    }

    #[test]
    fn an_args_override_names_the_message_of_its_export() {
        let text = text();
        assert!(text.contains("letgenerated::contract::v1::ParseRequest{text,..}=::api_bones_sdk::__private::decode_strict::<generated::contract::v1::ParseRequest>(&__args.to_vec())?;"), "{text}");
        assert!(text.contains("__client.parse(text)"), "{text}");
    }

    #[test]
    fn an_export_taking_its_message_whole_decodes_once_and_passes_it() {
        let text = flat(
            &built_from(&crate::common::whole_message_client(""), "api-bones").expect("expanded"),
        );
        assert!(text.contains("let__req=::api_bones_sdk::__private::decode_strict::<generated::contract::sdk::v1::DeriveArgs>(&__args.to_vec())?;"), "{text}");
        assert!(text.contains("__client.derive(__req)"), "{text}");
        assert!(!text.contains("DeriveArgs{request"), "{text}");
    }

    #[test]
    fn a_whole_message_taken_by_reference_is_passed_by_reference() {
        let text = flat(
            &built_from(&crate::common::whole_message_client(""), "api-bones").expect("expanded"),
        );
        assert!(text.contains("let__req=::api_bones_sdk::__private::decode_strict::<generated::contract::v1::Inspect>(&__args.to_vec())?;"), "{text}");
        assert!(text.contains("__client.inspect(&__req)"), "{text}");
    }

    #[test]
    fn an_export_without_parameters_takes_the_empty_message() {
        let text = text();
        assert!(
            text.contains("::api_bones_sdk::__private::no_args(&__args.to_vec())?;"),
            "{text}"
        );
        assert!(text.contains("__client.watch()"), "{text}");
    }

    #[test]
    fn every_message_a_shell_names_is_guarded_against_the_recorded_name() {
        let text = text();
        for name in [
            "generated::contract::sdk::v1::ListArgs\",\"contract.sdk.v1.ListArgs",
            "generated::contract::sdk::v1::Number\",\"contract.sdk.v1.Number",
            "generated::contract::v1::ParseRequest\",\"contract.v1.ParseRequest",
        ] {
            let (path, full_name) = name.split_once("\",\"").expect("a pair");
            let guard = format!(
                "const_:()=::core::assert!(::api_bones_sdk::__private::same_name(<{path}as::api_bones_sdk::__private::MessageName>::FULL_NAME,\"{full_name}\"),\"themessageapathnamesisnottheonethemodelrecorded\",);"
            );
            assert!(text.contains(&guard), "{guard} {text}");
        }
        assert!(
            text.contains("#[cfg(all(target_arch=\"wasm32\",any(feature=\"sdk-all\",feature=\"sdk-connect-pagination\",feature=\"sdk-m-list\")))]const_:()=::core::assert!("),
            "{text}"
        );
    }

    /// Rebuilds the sample with `change` applied to the export `method` of its
    /// model, for shapes the model itself never produces.
    fn changed(method: &str, change: impl FnOnce(&mut Export)) -> syn::Result<TokenStream> {
        expanded(SOURCE, "svc", |client| {
            let export = client
                .exports
                .iter_mut()
                .find(|export| export.method == method)
                .expect("the export");
            change(export);
        })
    }

    #[test]
    fn arguments_that_are_not_a_message_are_refused_by_the_expansion() {
        let error = changed("get", |export| {
            export.args = Wire::Wrapper(api_bones_sdk_model::Wrapper::UInt32);
        })
        .expect_err("refused");
        assert!(
            error.to_string().contains("arrive as a message of its own"),
            "{error}"
        );
    }

    #[test]
    fn a_result_is_the_proto_bytes_of_its_message_or_rejects_with_the_error() {
        let text = text();
        assert!(text.contains("let__out=__client.get(id).await.map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)?;let__bytes:::std::vec::Vec<u8>=::api_bones_sdk::__private::encode_message(&__out);::core::result::Result::Ok(::api_bones_sdk::__private::wasm_bindgen::JsValue::from(::api_bones_sdk::__private::js_sys::Uint8Array::from(__bytes.as_slice())))"), "{text}");
    }

    #[test]
    fn a_unit_result_resolves_to_the_empty_message() {
        let text = text();
        assert!(
            text.contains("let__bytes:::std::vec::Vec<u8>={let()=*&__out;::std::vec::Vec::new()};"),
            "{text}"
        );
    }

    #[test]
    fn a_scalar_result_is_its_well_known_wrapper() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export]
                pub async fn name(&self) -> Result<String, Error> { body() }
            }
        "#;
        let text = flat(&built_from(source, "svc").expect("expanded"));
        assert!(
            text.contains(
                "let__bytes:::std::vec::Vec<u8>=::api_bones_sdk::__private::encode_wrapped(&__out);"
            ),
            "{text}"
        );
        assert!(!text.contains("MessageName"), "{text}");
    }

    #[test]
    fn a_result_that_is_neither_a_message_nor_a_scalar_is_refused() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export]
                pub async fn many(&self) -> Result<Vec<String>, Error> { body() }
            }
        "#;
        let error = built_from_source_error(source);
        assert!(error.contains("generic type `Vec`"), "{error}");
    }

    fn built_from_source_error(source: &str) -> String {
        let file: syn::File = syn::parse_str(source).expect("a file");
        Model::from_files([&file]).expect_err("refused").to_string()
    }

    #[test]
    fn a_handle_export_returns_its_class_at_once() {
        let text = text();
        assert!(text.contains("__signal:::core::option::Option<::api_bones_sdk::__private::web_sys::AbortSignal>,)->ApiBonesJsNumbersClientWatchHandle{"), "{text}");
        assert!(text.contains("let__lazy=::api_bones_sdk::__private::Lazy::new(::api_bones_sdk::CallCtx::scope(::api_bones_sdk::CallCtx{traceparent:__traceparent,tracestate:__tracestate,baggage:__baggage,prefetch:::core::option::Option::None,},asyncmove{"), "{text}");
        assert!(
            text.contains("::core::result::Result::Ok(__client.watch().await)"),
            "{text}"
        );
        assert!(
            text.contains("::core::result::Result::Ok(__client.list(limit,since))"),
            "{text}"
        );
        assert!(
            text.contains("::core::result::Result::Ok(__client.get_all(ids))"),
            "{text}"
        );
        assert!(!text.contains("__client.list(limit,since).await"), "{text}");
        assert!(!text.contains("__client.get_all(ids).await"), "{text}");
        assert!(text.contains("let__cancel=__lazy.clone();::api_bones_sdk::__private::on_abort(&__signal,move||__cancel.cancel());ApiBonesJsNumbersClientGetAllHandle{inner:__lazy}"), "{text}");
        assert!(
            text.contains("js_name=\"api_bones__NumbersClient__list__Handle\""),
            "{text}"
        );
        for kind in ["Stream", "Batch"] {
            assert!(
                text.contains(&format!(
                    "inner:::api_bones_sdk::__private::Lazy<::api_bones_sdk::{kind}<generated::contract::sdk::v1::Number>>"
                )),
                "{kind} {text}"
            );
        }
    }

    #[test]
    fn a_list_export_opens_at_once_under_the_callers_context_and_keeps_the_list() {
        let text = text();
        let shell = text
            .split("pubfnlist_js(")
            .nth(1)
            .and_then(|rest| rest.split("pubfn").next())
            .expect("the list shell");
        assert!(
            shell.contains("let__list=::api_bones_sdk::__private::open_list(&__signal,||{::api_bones_sdk::CallCtx::with("),
            "{shell}"
        );
        assert!(
            shell.contains("::core::result::Result::Ok(__client.list(limit,since))"),
            "{shell}"
        );
        assert!(
            shell.contains("ApiBonesJsNumbersClientListHandle{inner:__list}"),
            "{shell}"
        );
        assert!(!shell.contains("Lazy"), "{shell}");
        assert!(!shell.contains("CallCtx::scope"), "{shell}");
        // The signal is the core's to act on: the shell wires no cancel.
        assert!(!shell.contains("on_abort"), "{shell}");
        assert!(!shell.contains("cancel"), "{shell}");
        let reads = shell.find("decode_strict").expect("the arguments");
        let opened = shell.find("open_list(").expect("the opening");
        assert!(
            opened < reads,
            "a refused argument reaches the handle: {shell}"
        );
        assert!(
            text.contains("inner:::std::rc::Rc<::api_bones_sdk::ListCall<generated::contract::sdk::v1::Number>>"),
            "{text}"
        );
    }

    #[test]
    fn a_list_class_forwards_every_operation_to_the_core() {
        let text = text();
        let class = list_class_of(&text);
        for name in [
            "next",
            "firstPage",
            "setPrefetch",
            "resumeAt",
            "cancel",
            "leave",
            "span",
        ] {
            assert!(
                class.contains(&format!("js_name=\"{name}\"")),
                "{name} {class}"
            );
        }
        for forwarded in [
            "::api_bones_sdk::__private::promise_started(asyncmove{match__list.next().await?{",
            "::api_bones_sdk::__private::promise_started(asyncmove{let__page=__list.first_page().await?;",
            "pubfnset_prefetch_js(&self,pages:u8){self.inner.set_prefetch(pages);}",
            "pubfnresume_at_js(&self,cursor:::std::string::String){self.inner.set_resume_at(cursor);}",
            "pubfncancel_js(&self){self.inner.cancel();}",
            "pubfnleave_js(&self){::api_bones_sdk::__private::leave(&self.inner);}",
            "self.inner.span()}",
        ] {
            assert!(class.contains(forwarded), "{forwarded} {class}");
        }
        assert!(!class.contains("js_name=\"abort\""), "{class}");
        assert!(!class.contains("Lazy"), "{class}");
        assert!(!class.contains("Cell<"), "no state of its own: {class}");
    }

    #[test]
    fn only_a_list_class_reads_a_first_page_takes_a_prefetch_and_can_be_left() {
        let text = text();
        for js in ["firstPage", "setPrefetch", "resumeAt", "leave"] {
            assert_eq!(
                text.matches(&format!("js_name=\"{js}\"")).count(),
                1,
                "{js} {text}"
            );
        }
    }

    /// The list's class, from its fields to its last member, `span()`.
    fn list_class_of(text: &str) -> &str {
        text.split("pubstructApiBonesJsNumbersClientListHandle")
            .nth(1)
            .and_then(|rest| rest.split_inclusive("self.inner.span()}").next())
            .expect("the list class")
    }

    #[test]
    fn a_list_export_takes_no_read_choice_of_its_own() {
        let text = text();
        assert!(text.contains("pubfnlist_js(&self,__args:::api_bones_sdk::__private::js_sys::Uint8Array,__traceparent:::core::option::Option<::std::string::String>,__tracestate:::core::option::Option<::std::string::String>,__baggage:::core::option::Option<::std::string::String>,__signal:::core::option::Option<::api_bones_sdk::__private::web_sys::AbortSignal>,)->ApiBonesJsNumbersClientListHandle"), "{text}");
        assert!(text.contains("::api_bones_sdk::CallCtx{traceparent:__traceparent,tracestate:__tracestate,baggage:__baggage,prefetch:::core::option::Option::None,}"), "{text}");
        assert!(!text.contains("__prefetch"), "{text}");
        assert!(!text.contains("first_only"), "{text}");
    }

    #[test]
    fn a_handle_class_has_next_cancel_and_span() {
        let text = text();
        assert!(text.contains("js_name=\"next\""), "{text}");
        assert!(text.contains("js_name=\"cancel\""), "{text}");
        assert!(text.contains("js_name=\"span\""), "{text}");
        assert!(text.contains("let::core::option::Option::Some(__handle)=__lazy.open().await?else{return::core::result::Result::Ok(::api_bones_sdk::__private::wasm_bindgen::JsValue::UNDEFINED);};"), "{text}");
        assert!(text.contains("::core::option::Option::None=>{::core::result::Result::Ok(::api_bones_sdk::__private::wasm_bindgen::JsValue::UNDEFINED)}"), "{text}");
        assert!(text.contains("self.inner.cancel();"), "{text}");
        assert!(text.contains("self.inner.span()"), "{text}");
    }

    #[test]
    fn a_list_page_is_the_page_message_of_its_encoded_items() {
        let text = text();
        assert!(
            text.contains("::api_bones_sdk::__private::encode_page(&__page,|__item|::api_bones_sdk::__private::encode_message(__item))"),
            "{text}"
        );
    }

    /// Every handle delivers its bytes alone: a list page keeps no hold on its
    /// items, because the cache owns them.
    #[test]
    fn every_handle_delivers_its_bytes_alone() {
        let text = text();
        assert!(!text.contains("PageHold"), "{text}");
        assert!(!text.contains("Array::of2"), "{text}");
        assert!(!text.contains("from_str"), "{text}");
    }

    #[test]
    fn a_batch_chunk_is_the_chunk_message_in_request_order() {
        let text = text();
        assert!(
            text.contains("::api_bones_sdk::__private::encode_batch_chunk(&__page,|__item|::api_bones_sdk::__private::encode_message(__item))"),
            "{text}"
        );
    }

    #[test]
    fn a_stream_item_is_its_message() {
        let text = text();
        assert!(
            text.contains("let__bytes:::std::vec::Vec<u8>={::api_bones_sdk::__private::encode_message(&__page)};"),
            "{text}"
        );
    }

    /// A stream checks its objects at the first read, before opening.
    #[test]
    fn a_stream_checks_its_objects_at_the_first_read_before_opening() {
        let source = r#"
            #[client(object)]
            pub struct View;
            #[client(object)]
            pub struct Part;
            #[client(object, surface = "s", proto = generated::contract::sdk::v1)]
            impl View {
                #[export]
                pub async fn watch(&self, part: &Part) -> Stream<generated::contract::sdk::v1::Number> { body() }
            }
        "#;
        let text = flat(&built_from(source, "svc").expect("expanded"));
        assert!(
            text.contains("let__release=::std::rc::Rc::clone(&__held);let__handle_bytes=__handle.to_vec();let__obj_part_bytes=__obj_part.to_vec();"),
            "the handle bytes of the receiver and the parameter are kept: {text}"
        );
        let check = "iflet::core::result::Result::Err(__error)=(||->::core::result::Result<(),::api_bones_sdk::Error>{::api_bones_sdk::__private::object_get::<View>(&__handle_bytes)?;::api_bones_sdk::__private::object_get::<Part>(&__obj_part_bytes)?;::core::result::Result::Ok(())})(){__release.take();return::core::result::Result::Err(__error);}";
        let checked = text.find(check).expect("the opening call checks");
        let opened = text.find("__client.watch(").expect("the export is called");
        assert!(checked < opened, "checked before opening: {text}");
        assert!(
            text.contains("pubfnnext_js(&self)"),
            "a pending read leaves cancel() callable: {text}"
        );
        assert!(!text.contains("&mutself"), "{text}");
    }

    #[test]
    fn a_scalar_item_of_a_handle_is_its_well_known_wrapper() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export]
                pub async fn names(&self) -> Stream<String> { body() }
            }
        "#;
        let text = flat(&built_from(source, "svc").expect("expanded"));
        assert!(
            text.contains("{::api_bones_sdk::__private::encode_wrapped(&__page)};"),
            "{text}"
        );
    }

    #[test]
    fn a_sync_export_returns_the_bytes_or_throws_the_call_error_bytes() {
        let text = text();
        assert!(
            text.contains("js_name=\"api_bones__NumbersClient__label\""),
            "{text}"
        );
        assert!(text.contains("pubfnlabel_js(&self,__args:::api_bones_sdk::__private::js_sys::Uint8Array)->::core::result::Result<::api_bones_sdk::__private::js_sys::Uint8Array,::api_bones_sdk::__private::wasm_bindgen::JsValue>"), "{text}");
        assert!(text.contains(".map(|__bytes|::api_bones_sdk::__private::js_sys::Uint8Array::from(__bytes.as_slice())).map_err(|__error|::api_bones_sdk::__private::wasm_bindgen::JsValue::from(::api_bones_sdk::__private::js_sys::Uint8Array::from(::api_bones_sdk::__private::encode_call_error(&__error).as_slice())))"), "{text}");
        assert!(text.contains("let__out=__client.label(&kind);::core::result::Result::Ok(::api_bones_sdk::__private::encode_wrapped(&__out))"), "{text}");
        assert!(
            text.contains("__client.reset();::core::result::Result::Ok(::std::vec::Vec::new())"),
            "{text}"
        );
        assert!(text.contains("let__out=__client.check().map_err(::core::convert::Into::<::api_bones_sdk::Error>::into)?;::core::result::Result::Ok({let()=*&__out;"), "{text}");
        assert!(
            text.contains("let__out=__client.parse(text).map_err("),
            "{text}"
        );
    }

    #[test]
    fn a_part_of_a_name_with_a_double_underscore_is_refused() {
        let error = built("a__b").expect_err("refused");
        assert!(error.to_string().contains("`__`"), "{error}");
    }

    #[test]
    fn the_wasm_names_are_refused_when_a_method_has_a_double_underscore() {
        let file: syn::File = syn::parse_str(
            "#[client(surface = \"s\")] impl C { #[export(sync)] fn a__b(&self) {} }",
        )
        .expect("a file");
        let model = Model::from_files([&file]).expect("a model");
        let syn::Item::Impl(item) = &file.items[0] else {
            return;
        };
        let functions: Vec<Member> = item
            .items
            .iter()
            .filter_map(|member| match member {
                syn::ImplItem::Fn(function) => Some(Member::of_fn(&function.sig)),
                _ => None,
            })
            .collect();
        let error = expand(
            "svc",
            &model.clients[0],
            &Home::Impl(&item.self_ty),
            &functions,
        )
        .expect_err("refused");
        assert!(error.to_string().contains("method"), "{error}");
    }

    #[test]
    fn a_client_without_exports_is_gated_by_its_surface_alone() {
        let file: syn::File =
            syn::parse_str("#[client(surface = \"s\")] impl C {}").expect("a file");
        let model = Model::from_files([&file]).expect("a model");
        let syn::Item::Impl(item) = &file.items[0] else {
            return;
        };
        let text = flat(
            &expand("svc", &model.clients[0], &Home::Impl(&item.self_ty), &[]).expect("expanded"),
        );
        assert!(
            text.contains("any(feature=\"sdk-all\",feature=\"sdk-s\")"),
            "{text}"
        );
        assert!(text.contains("js_name=\"svc__C__new\""), "{text}");
    }

    #[test]
    fn the_shape_of_an_export_the_model_would_refuse_is_refused_here_too() {
        let model = Model::default();
        let file: syn::File =
            syn::parse_str("impl C { fn f(&self) -> u32 { 1 } }").expect("a file");
        let syn::Item::Impl(item) = &file.items[0] else {
            return;
        };
        let function = item
            .items
            .iter()
            .find_map(|member| match member {
                syn::ImplItem::Fn(function) => Some(function),
                _ => None,
            })
            .expect("a fn");
        let export = Export {
            method: "f".to_owned(),
            shape: Shape::Method,
            sync: false,
            local: false,
            surface: "s".to_owned(),
            input: Input::Fields(Vec::new()),
            args: Wire::Empty,
            ret: Return::Value(Wire::Wrapper(api_bones_sdk_model::Wrapper::UInt32)),
            gate: None,
            js_name: None,
        };
        let client = Client {
            ty: "C".to_owned(),
            module: false,
            object: false,
            surface: "s".to_owned(),
            proto: None,
            exports: vec![export],
            options: None,
        };
        assert_eq!(model.clients.len(), 0);
        let refused = |client: &Client| {
            expand(
                "svc",
                client,
                &Home::Impl(&item.self_ty),
                &[Member::of_fn(&function.sig)],
            )
            .expect_err("refused")
            .to_string()
        };
        let error = refused(&client);
        assert!(error.contains("async export returns"), "{error}");
        let with = |sync: bool, ret: Return| Client {
            exports: vec![Export {
                sync,
                ret,
                ..client.exports[0].clone()
            }],
            ..client.clone()
        };
        let handle = |item: Wire| Return::Handle {
            kind: HandleKind::List,
            item,
        };
        let error = refused(&with(
            false,
            handle(Wire::Wrapper(api_bones_sdk_model::Wrapper::UInt32)),
        ));
        assert!(error.contains("yields one type"), "{error}");
        let error = refused(&with(false, handle(Wire::Empty)));
        assert!(error.contains("a message or a scalar"), "{error}");
        let error = refused(&with(true, handle(Wire::Empty)));
        assert!(error.contains("never returns a handle"), "{error}");
    }

    #[test]
    fn an_object_parameter_is_an_argument_of_the_call_and_never_a_field() {
        let source = crate::common::PIN_CLIENT_FIRST;
        let text = flat(&built_from(source, "api-bones").expect("expanded"));
        assert!(text.contains("__client.same_widget(&a,&b)"), "{text}");
        assert!(
            text.contains(
                "leta=::api_bones_sdk::__private::object_get::<WidgetView>(&__obj_a.to_vec())?;"
            ),
            "{text}"
        );
        assert!(text.contains("__client.pin(&view,tag).await"), "{text}");
        assert!(text.contains("PinArgs{tag,..}="), "{text}");
    }

    #[test]
    fn an_async_export_resolves_its_objects_before_the_promise_starts() {
        let source = crate::common::PIN_CLIENT_FIRST;
        let text = flat(&built_from(source, "api-bones").expect("expanded"));
        let resolved = text
            .find("let__resolved=(||->::core::result::Result<_,::api_bones_sdk::Error>{::core::result::Result::Ok((::api_bones_sdk::__private::object_get::<WidgetView>(&__obj_view.to_vec())?,))})();")
            .unwrap_or_else(|| panic!("{text}"));
        let promise = text[resolved..]
            .find("::api_bones_sdk::__private::promise(__signal,")
            .unwrap_or_else(|| panic!("{text}"));
        let bound = text[resolved..]
            .find("let(view,)=__resolved?;")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(promise < bound, "{text}");
    }
}

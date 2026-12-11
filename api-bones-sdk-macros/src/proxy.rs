// SPDX-License-Identifier: MIT
//! The test lane proxy of a `#[client]` impl.
//!
//! With the consumer's features `testkit` and `uniffi` on a native target, a
//! client type `T` gets a twin `TProxy(api_bones_sdk::lane::Client<T>)` with
//! the signature of every export. Where no lane is installed, a call runs on
//! the real client, so the proxy changes nothing. Where one is, the call
//! crosses the lane: its arguments are encoded as the same message the uniffi
//! export decodes, and its result is decoded from the bytes the lane returns.
//!
//! - `TProxy::from_client(client)` wraps a client that was built elsewhere,
//!   such as one an SDK opened with its siblings.
//! - The constructor is `TProxy::new(base_url, env)` over `T::new`; a client
//!   with options also gets `TProxy::with_options(options, direct)`, which
//!   hands the encoded options to the lane and `direct` to the real client.
//! - Every export keeps its name, its parameters and its return type, but for
//!   the handles: a `ListCall`, `Batch` or `Stream` becomes the lane's
//!   `api_bones_sdk::lane` type of the same name, which is the real handle
//!   when the call ran directly.
//! - A constant is a function named like it in lower case, so a lane can
//!   route it: `MAX_PAGE_SIZE` is `max_page_size()`.
//! - A function or constant, which has no client, picks its arm from
//!   `api_bones_sdk::lane::current()` and calls through
//!   `Remote::statics(lane, client)`.
//! - The call's context is read by the lane's `Remote` as the call starts, so
//!   the caller's trace fields cross with it; the generated code never names
//!   `CallCtx`.
//! - A `#[client]` module `m` gets a sibling module `m_proxy` behind the same
//!   features, with a function for every export, named and typed like it, that
//!   picks its arm the same way. The functions are defined inside `m`, so
//!   their signatures resolve as the exports' own, and `m_proxy` re-exports
//!   them; nothing is imported that the code does not use.
//! - An object type `T` gets `TProxy(pub api_bones_sdk::lane::Client<T>)` and
//!   its exports. An object crosses the lane as the id the lane keeps it under:
//!   an export that returns one turns the id into its proxy
//!   (`api_bones_sdk::lane::Client::opened`), and an object parameter goes in
//!   the call's object list, in parameter order, never in the arguments
//!   message. With no lane installed the proxy wraps the real object.
//! - A `#[client(host)]` trait `T` gets `__LaneHost<T>`, the lane's dispatcher
//!   over an implementation: it decodes a method's arguments message, calls
//!   the method and answers its `HostReply`. A `&dyn T` parameter answers
//!   while its call runs, an `Arc<dyn T>` one for as long as the lane keeps
//!   it.
//! - A `Result` whose error is a named type of the client cannot cross a lane,
//!   which returns the SDK's error alone; the proxy is then a gated
//!   `compile_error!`.
//!
//! Everything the code touches outside the crate is reached through
//! `api_bones_sdk::__private` and `api_bones_sdk::lane`.

use std::cell::RefCell;
use std::collections::BTreeSet;

use api_bones_sdk_model::{
    Client, Env, Export, HandleKind, HostAnswer, HostInterface, Input, Param, ProtoRef, Return,
    Shape, Wire, classify_wire, export_name,
};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Ident, Item, ItemMod, ItemTrait, TraitItem, Type, UseTree};

use crate::common::{Extras, Opened, head, private, upper_camel};
use crate::wasm::{Home, Member, message_path, named};

/// The attribute that compiles an item only where the lane exists: with the
/// consumer's features `testkit` and `uniffi` on a native target.
fn gate() -> TokenStream {
    quote! {
        #[cfg(all(
            feature = "testkit",
            feature = "uniffi",
            not(target_arch = "wasm32")
        ))]
    }
}

/// The dispatcher's name for the host interface `name`.
fn dispatcher_ident(name: &Ident) -> Ident {
    format_ident!("__LaneHost{}", name)
}

/// The `HostReply` of the method call `call` that answers as `answer`.
fn host_reply(answer: &HostAnswer, call: &TokenStream) -> TokenStream {
    let reply = quote!(::api_bones_sdk::lane::HostReply);
    match answer {
        HostAnswer::Bool => quote!(#reply::Held(#call)),
        HostAnswer::Fallible => quote! {
            match #call {
                ::core::result::Result::Ok(__held) => #reply::Held(__held),
                ::core::result::Result::Err(_) => #reply::Unavailable,
            }
        },
        HostAnswer::Bytes => quote! {
            match #call.await {
                ::core::result::Result::Ok(__bytes) => #reply::Bytes(__bytes),
                ::core::result::Result::Err(_) => #reply::Unavailable,
            }
        },
        HostAnswer::Message(_) => {
            let private = private();
            quote! {
                match #call.await {
                    ::core::result::Result::Ok(__message) => {
                        #reply::Bytes(#private::encode_message(&__message))
                    }
                    ::core::result::Result::Err(_) => #reply::Unavailable,
                }
            }
        }
    }
}

/// The lane dispatcher of a `#[client(host)]` trait: `__LaneHost<Trait>` over
/// anything that dereferences to an implementation.
pub(crate) fn host_dispatcher(item: &ItemTrait, host: &HostInterface) -> syn::Result<TokenStream> {
    let gate = gate();
    let private = private();
    let name = &item.ident;
    let dispatcher = dispatcher_ident(name);
    let visibility = &item.vis;
    let declared = item.items.iter().filter_map(|member| match member {
        TraitItem::Fn(method) => Some(&method.sig.ident),
        _ => None,
    });
    let mut arms = Vec::new();
    for (method, ident) in host.methods.iter().zip(declared) {
        let wire = &method.name;
        let path = message_path(&method.args)?;
        let names: Vec<Ident> = method
            .params
            .iter()
            .map(|param| format_ident!("{}", param.name))
            .collect();
        let passed = method.params.iter().zip(&names).map(|(param, name)| {
            if param.by_ref {
                quote!(&#name)
            } else {
                quote!(#name)
            }
        });
        let answer = host_reply(&method.answer, &quote!(__host.#ident(#(#passed),*)));
        arms.push(quote! {
            #wire => match #private::decode_strict::<#path>(__args) {
                ::core::result::Result::Ok(#path { #(#names,)* .. }) => {
                    ::core::result::Result::Ok(#answer)
                }
                ::core::result::Result::Err(__error) => ::core::result::Result::Err(__error),
            },
        });
    }
    let unknown = format!("`{name}` has no method `{{}}`");
    Ok(quote! {
        #gate
        #[doc(hidden)]
        #visibility struct #dispatcher<__T>(#visibility __T);

        #gate
        const _: fn(&dyn #name) = |__host| {
            let _: &dyn ::api_bones_sdk::lane::HostDispatch = &#dispatcher(__host);
        };

        #gate
        impl<__T> ::api_bones_sdk::lane::HostDispatch for #dispatcher<__T>
        where
            __T: ::core::ops::Deref,
            __T::Target: #name,
        {
            fn dispatch<'__a>(
                &'__a self,
                __method: &'__a ::core::primitive::str,
                __args: &'__a [u8],
            ) -> ::api_bones_sdk::lane::HostReplying<'__a> {
                ::std::boxed::Box::pin(async move {
                    let __host = ::core::ops::Deref::deref(&self.0);
                    match __method {
                        #(#arms)*
                        __other => ::core::result::Result::Err(
                            ::api_bones_sdk::Error::invalid_argument(
                                ::std::format!(#unknown, __other),
                            ),
                        ),
                    }
                })
            }
        }
    })
}

/// The proxy of one client: its type, constructors and exports. A client with
/// constructors opens over the proxy of a shared client; a shared one lends its
/// lane client to them.
pub(crate) fn expand_with(
    service: &str,
    client: &Client,
    self_ty: &Type,
    members: &[Member],
    extras: &Extras<'_>,
) -> syn::Result<TokenStream> {
    let gate = gate();
    if let Some(refusal) = named_error(client) {
        return Ok(refusal);
    }
    let proxy = format_ident!("{}Proxy", client.ty);
    let mut methods = shells(service, client, &Home::Impl(self_ty), members)?;
    for opened in extras.constructors {
        methods.push(constructor(service, client, self_ty, opened)?);
    }
    if client.object {
        return Ok(quote! {
            #gate
            impl #proxy {
                #(#methods)*
            }
        });
    }
    let name = &client.ty;
    let private = private();
    let options = client.options.as_ref().map(|message| {
        let path = message_path(message)?;
        Ok::<_, syn::Error>(quote! {
            /// The same client with the options message `options` applied: the
            /// lane receives its encoding, and `direct` applies the same
            /// options to the real client where no lane is installed.
            ///
            /// # Errors
            /// The refusal of `direct`.
            pub fn with_options<E>(
                self,
                options: &#path,
                direct: impl ::core::ops::FnOnce(#self_ty, &#path) -> ::core::result::Result<#self_ty, E>,
            ) -> ::core::result::Result<Self, E> {
                self.0
                    .with_options(#private::encode_message(options), |__client, _| {
                        direct(__client, options)
                    })
                    .map(Self)
            }
        })
    });
    let options = options.transpose()?;
    let lent = extras.shared.then(|| {
        quote! {
            #gate
            impl #proxy {
                /// The lane client of this proxy, for the constructor of a client
                /// opened over it: the field is private to the module that
                /// declares the proxy.
                pub(crate) fn lane_client(&self) -> &::api_bones_sdk::lane::Client<#self_ty> {
                    &self.0
                }
            }
        }
    });
    Ok(quote! {
        #gate
        #[derive(::core::clone::Clone)]
        pub struct #proxy(::api_bones_sdk::lane::Client<#self_ty>);

        #lent

        #gate
        impl #proxy {
            /// A client of the server at `base_url`, calling as `env` says.
            ///
            /// # Errors
            /// What the real client's constructor refuses.
            pub fn new(
                base_url: &::core::primitive::str,
                env: ::api_bones_sdk::call::CallEnv,
            ) -> ::core::result::Result<Self, ::api_bones_sdk::Error> {
                ::api_bones_sdk::lane::Client::open(#name, base_url, env, <#self_ty>::new)
                    .map(Self)
            }

            /// The proxy of a client already built, as the real one or as the
            /// lane's: one an SDK opened together with its siblings.
            #[must_use]
            pub fn from_client(client: ::api_bones_sdk::lane::Client<#self_ty>) -> Self {
                Self(client)
            }

            #options

            #(#methods)*
        }
    })
}

/// The proxy of a client constructor: `<method>(arg: &AProxy) -> TProxy`. The
/// real client is opened over the real argument; on a lane, the argument's lane
/// opens the client by the export `<svc>__<T>__<method>` and answers its handle.
fn constructor(
    service: &str,
    client: &Client,
    self_ty: &Type,
    opened: &Opened,
) -> syn::Result<TokenStream> {
    let method = format_ident!("{}", opened.constructor.method);
    let export = export_name(service, &client.ty, &opened.constructor.method)
        .map_err(|error| named(&error))?;
    let proxy = format_ident!("{}Proxy", client.ty);
    let name = &client.ty;
    let mut arg = opened.arg.clone();
    if let Some(last) = arg.segments.last_mut() {
        last.ident = format_ident!("{}Proxy", last.ident);
    }
    Ok(quote! {
        /// The client opened over the client `arg` shares its connection and
        /// state with.
        #[must_use]
        pub fn #method(arg: &#arg) -> #proxy {
            match arg.lane_client() {
                ::api_bones_sdk::lane::Client::Direct(__client) => {
                    #proxy(::api_bones_sdk::lane::Client::Direct(<#self_ty>::#method(__client)))
                }
                ::api_bones_sdk::lane::Client::Lane(__remote) => {
                    #proxy(
                        __remote
                            .kept(#name, __remote.call_blocking(#export, ::std::vec::Vec::new()))
                            .unwrap_or_else(|__error| {
                                ::core::panic!("lane call {} failed: {__error}", #export)
                            }),
                    )
                }
            }
        }
    })
}

/// The proxy of one client module, in two parts.
pub(crate) struct ModuleTwin {
    /// Appended to the module: a function for every export, written where the
    /// export's own signature is, so every name in it resolves as the export's
    /// does, with no import; and the proxy of each object the module imports
    /// by name, beside that import.
    pub(crate) inside: TokenStream,
    /// Beside the module: the aliases of the messages the functions encode and
    /// decode, written where the attribute's `proto` path is, and the sibling
    /// `<module>_proxy` that re-exports every function under its export's name.
    pub(crate) beside: TokenStream,
}

/// The proxy of one client module. Nothing in it is imported unless it is used:
/// the functions name the module's items through `self`, the messages through
/// `super`, and an object's proxy where the module names the object.
pub(crate) fn module(
    service: &str,
    client: &Client,
    item: &ItemMod,
    members: &[Member],
) -> syn::Result<ModuleTwin> {
    if let Some(refusal) = named_error(client) {
        return Ok(ModuleTwin {
            inside: TokenStream::new(),
            beside: refusal,
        });
    }
    let gate = gate();
    let module = &item.ident;
    let proxy = format_ident!("{module}_proxy");
    let home = Home::Module(module);
    let messages = Messages::Aliased {
        module: upper_camel(module.to_string().trim_start_matches("r#")),
        used: RefCell::new(Vec::new()),
    };
    let shells: Vec<Shell<'_>> = carried(client, members)
        .map(|(export, member)| Shell {
            service,
            client,
            home: &home,
            export,
            member,
            messages: &messages,
        })
        .collect();
    let functions = shells
        .iter()
        .map(Shell::expand)
        .collect::<syn::Result<Vec<_>>>()?;
    let reexports: Vec<TokenStream> = shells
        .iter()
        .filter(|shell| shell.export.gate.is_none())
        .map(|shell| {
            let inner = shell.ident();
            let outer = shell.name();
            quote!(#inner as #outer)
        })
        .collect();
    let gated_reexports = shells.iter().filter_map(|shell| {
        let own = shell.export.gate.as_ref()?;
        let (inner, outer) = (shell.ident(), shell.name());
        Some(quote! {
            #[cfg(feature = #own)]
            pub use super::#module::#inner as #outer;
        })
    });
    let objects: BTreeSet<String> = shells.iter().flat_map(Shell::objects_named).collect();
    let imports = object_imports(item, &objects);
    let aliases = messages.aliases();
    let doc = format!("The test lane's twin of the module `{}`.", client.ty);
    let reexport = (!reexports.is_empty()).then(|| {
        quote! {
            #[doc(inline)]
            pub use super::#module::{#(#reexports),*};
        }
    });
    let reexport = quote!(#reexport #(#gated_reexports)*);
    // A `mod` token in a macro body reads to source analysis as a file the
    // macro may declare; the keyword is therefore built as a value.
    let keyword = syn::token::Mod::default();
    Ok(ModuleTwin {
        inside: quote! {
            #(
                #gate
                #imports
            )*
            #(
                #gate
                #functions
            )*
        },
        beside: quote! {
            #(
                #gate
                #aliases
            )*

            #gate
            #[doc = #doc]
            pub #keyword #proxy {
                #reexport
            }
        },
    })
}

/// How the generated code names a proto message.
enum Messages {
    /// At its path as written: the code sits where the attribute does.
    Written,
    /// Through a private alias beside the module, written where the attribute
    /// is, as `super::<alias>` from inside the module. `used` holds every path
    /// named so far with its alias, so an alias exists only once it is used.
    Aliased {
        module: String,
        used: RefCell<Vec<(String, syn::Path, Ident)>>,
    },
}

impl Messages {
    /// The type path of `message` as the generated code writes it.
    fn path(&self, message: &ProtoRef) -> syn::Result<TokenStream> {
        let path = message_path(message)?;
        let Self::Aliased { module, used } = self else {
            return Ok(quote!(#path));
        };
        let mut used = used.borrow_mut();
        let alias = if let Some((_, _, alias)) =
            used.iter().find(|(written, _, _)| *written == message.path)
        {
            alias.clone()
        } else {
            let alias = format_ident!("{module}LaneMessage{}", used.len());
            used.push((message.path.clone(), path, alias.clone()));
            alias
        };
        Ok(quote!(super::#alias))
    }

    /// The alias of every message named, as a type alias item.
    fn aliases(&self) -> Vec<TokenStream> {
        let Self::Aliased { used, .. } = self else {
            return Vec::new();
        };
        used.borrow()
            .iter()
            .map(|(_, path, alias)| quote!(type #alias = #path;))
            .collect()
    }
}

/// The proxy import of every object in `objects` that `item` imports by name:
/// the same path with the object's proxy at its end, under the proxy of the
/// name it is bound to. An object the module defines, or reaches through a
/// glob, has its proxy beside it already.
fn object_imports(item: &ItemMod, objects: &BTreeSet<String>) -> Vec<TokenStream> {
    let mut out = Vec::new();
    for member in item.content.iter().flat_map(|(_, items)| items) {
        let Item::Use(import) = member else {
            continue;
        };
        let cfgs: Vec<_> = import
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("cfg"))
            .collect();
        let leading = import.leading_colon;
        let mut leaves = Vec::new();
        use_leaves(&import.tree, &mut Vec::new(), &mut leaves);
        for (prefix, name, binding) in leaves {
            if !objects.contains(&binding.to_string()) {
                continue;
            }
            let name = format_ident!("{name}Proxy");
            let binding = format_ident!("{binding}Proxy");
            out.push(quote! {
                #(#cfgs)*
                use #leading #(#prefix::)* #name as #binding;
            });
        }
    }
    out
}

/// Every name `tree` imports: its path, its name and the name it is bound to.
fn use_leaves(tree: &UseTree, prefix: &mut Vec<Ident>, out: &mut Vec<(Vec<Ident>, Ident, Ident)>) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.clone());
            use_leaves(&path.tree, prefix, out);
            prefix.pop();
        }
        UseTree::Name(name) => out.push((prefix.clone(), name.ident.clone(), name.ident.clone())),
        UseTree::Rename(rename) => {
            out.push((prefix.clone(), rename.ident.clone(), rename.rename.clone()));
        }
        UseTree::Glob(_) => {}
        UseTree::Group(group) => {
            for tree in &group.items {
                use_leaves(tree, prefix, out);
            }
        }
    }
}

/// The gated `compile_error!` that replaces the proxy of a client with an
/// export whose error a lane cannot carry.
fn named_error(client: &Client) -> Option<TokenStream> {
    let (method, error) = client.exports.iter().find_map(|export| match &export.ret {
        Return::Result {
            error: api_bones_sdk_model::ErrorRef::Named(name),
            ..
        }
        | Return::Object {
            error: Some(api_bones_sdk_model::ErrorRef::Named(name)),
            ..
        } => Some((export.method.as_str(), name.as_str())),
        _ => None,
    })?;
    let gate = gate();
    let message = format!(
        "`{}::{method}` returns `Result<_, {error}>`: a test lane carries `api_bones_sdk::Error` alone, so the export must return that",
        client.ty
    );
    Some(quote! {
        #gate
        ::core::compile_error!(#message);
    })
}

/// The proxy's function of every export, in source order.
fn shells(
    service: &str,
    client: &Client,
    home: &Home<'_>,
    members: &[Member],
) -> syn::Result<Vec<TokenStream>> {
    carried(client, members)
        .map(|(export, member)| {
            Shell {
                service,
                client,
                home,
                export,
                member,
                messages: &Messages::Written,
            }
            .expand()
        })
        .collect()
}

/// Every export with its member, in source order.
fn carried<'a>(
    client: &'a Client,
    members: &'a [Member],
) -> impl Iterator<Item = (&'a Export, &'a Member)> {
    // A `CallEnv` does not cross a lane, so its export has no twin.
    client
        .exports
        .iter()
        .zip(members)
        .filter(|(_, member)| !member.takes_env())
}

/// The proxy of the object type `ty`: its type and nothing else; its exports
/// are the ones of the type's own `#[client(object)]` impl.
pub(crate) fn object(ty: &Ident) -> TokenStream {
    let gate = gate();
    let proxy = format_ident!("{ty}Proxy");
    quote! {
        #gate
        /// The test lane's twin of the object: the real one, or the id the lane
        /// keeps it under.
        pub struct #proxy(pub ::api_bones_sdk::lane::Client<#ty>);
    }
}

/// `tokens` with every identifier `object` replaced by its proxy's.
fn proxied(tokens: TokenStream, object: &Ident) -> TokenStream {
    use proc_macro2::{Group, TokenTree};
    tokens
        .into_iter()
        .map(|tree| match tree {
            TokenTree::Ident(ident) if ident == *object => {
                TokenTree::Ident(format_ident!("{object}Proxy"))
            }
            TokenTree::Group(group) => {
                let mut mapped = Group::new(group.delimiter(), proxied(group.stream(), object));
                mapped.set_span(group.span());
                TokenTree::Group(mapped)
            }
            other => other,
        })
        .collect()
}

/// The object type a parameter of type `&T` names.
fn referent(ty: &Type) -> Option<&Ident> {
    let Type::Reference(reference) = ty else {
        return None;
    };
    let Type::Path(path) = &*reference.elem else {
        return None;
    };
    path.path.get_ident()
}

/// What the expansion of one export needs to know.
struct Shell<'a> {
    service: &'a str,
    client: &'a Client,
    home: &'a Home<'a>,
    export: &'a Export,
    member: &'a Member,
    messages: &'a Messages,
}

impl Shell<'_> {
    fn expand(&self) -> syn::Result<TokenStream> {
        let name = self.ident();
        let hidden = matches!(self.home, Home::Module(_)).then(|| quote!(#[doc(hidden)]));
        let asyncness = self.member.asyncness.then(|| quote!(async));
        let receiver = (self.export.shape == Shape::Method).then(|| quote!(&self,));
        let inputs = self.inputs();
        let output = self.output()?;
        let direct = self.direct();
        let lane = self.lane()?;
        let body = match self.export.shape {
            Shape::Method => quote! {
                match &self.0 {
                    ::api_bones_sdk::lane::Client::Direct(__client) => { #direct }
                    ::api_bones_sdk::lane::Client::Lane(__remote) => { #lane }
                }
            },
            Shape::Function | Shape::Constant => {
                let client = &self.client.ty;
                quote! {
                    match ::api_bones_sdk::lane::current() {
                        ::core::option::Option::None => { #direct }
                        ::core::option::Option::Some(__lane) => {
                            let __remote = ::api_bones_sdk::lane::Remote::statics(__lane, #client);
                            #lane
                        }
                    }
                }
            }
        };
        let own = self
            .export
            .gate
            .as_ref()
            .map(|name| quote!(#[cfg(feature = #name)]));
        Ok(quote! {
            #own
            #hidden
            pub #asyncness fn #name(#receiver #(#inputs),*) #output {
                #body
            }
        })
    }

    /// The object type of parameter `index`, if that parameter is an object.
    fn object_param(&self, index: usize) -> Option<&Ident> {
        let param = self.export.input.params().get(index)?;
        let (_, ty) = self.member.inputs.get(index)?;
        param.object.then(|| referent(ty)).flatten()
    }

    /// The parameters of the proxy's function: an object is its proxy.
    fn inputs(&self) -> Vec<TokenStream> {
        self.member
            .inputs
            .iter()
            .enumerate()
            .map(|(index, (name, ty))| {
                if let Some(object) = self.object_param(index) {
                    let ty = proxied(quote!(#ty), object);
                    quote!(#name: #ty)
                } else {
                    quote!(#name: #ty)
                }
            })
            .collect()
    }

    /// Each host interface parameter, in parameter order: the statement that
    /// puts a borrowed one behind its dispatcher, and the lane's `Host` of it.
    fn hosts(&self) -> Vec<(Option<TokenStream>, TokenStream)> {
        self.member
            .host_inputs(self.export, dispatcher_ident)
            .map(|(name, ty, path)| {
                let host = quote!(::api_bones_sdk::lane::Host);
                if Env::host_owned(ty).is_some() {
                    let kept = quote!(#host::Retained(::std::sync::Arc::new(#path(#name))));
                    (None, kept)
                } else {
                    let held = format_ident!("__host_{}", name);
                    (
                        Some(quote!(let #held = #path(#name);)),
                        quote!(#host::Borrowed(&#held)),
                    )
                }
            })
            .collect()
    }

    /// The names of the parameters that are objects, in parameter order.
    fn objects(&self) -> Vec<&Ident> {
        self.member
            .inputs
            .iter()
            .enumerate()
            .filter(|(index, _)| self.object_param(*index).is_some())
            .map(|(_, (name, _))| name)
            .collect()
    }

    /// The name the proxy's function is defined under: its name on a client's
    /// proxy and, inside a client module, a name of its own beside the export's,
    /// which the sibling `<module>_proxy` re-exports as its name.
    fn ident(&self) -> Ident {
        match self.home {
            Home::Impl(_) => self.name(),
            Home::Module(_) => format_ident!("lane_twin_{}", self.name()),
        }
    }

    /// The object types this export's function names by their proxy.
    fn objects_named(&self) -> Vec<String> {
        let params = (0..self.member.inputs.len())
            .filter_map(|index| self.object_param(index))
            .map(ToString::to_string);
        let ret = match &self.export.ret {
            Return::Object { name, .. } => Some(name.clone()),
            _ => None,
        };
        params.chain(ret).collect()
    }

    /// The name of the proxy's function: the export's, a constant's in lower
    /// case.
    fn name(&self) -> Ident {
        match self.export.shape {
            Shape::Constant => format_ident!("{}", self.member.ident.to_string().to_lowercase()),
            Shape::Method | Shape::Function => self.member.ident.clone(),
        }
    }

    /// The type argument of the declared return type: what a handle yields,
    /// the success value of a `Result`.
    fn argument(&self) -> Option<Type> {
        self.member
            .output
            .as_ref()
            .and_then(|ty| head(ty).1.into_iter().next())
    }

    /// The return type of the proxy's function, with its arrow.
    fn output(&self) -> syn::Result<TokenStream> {
        let Some(ty) = &self.member.output else {
            return Ok(TokenStream::new());
        };
        match &self.export.ret {
            Return::Handle { kind, .. } => {
                let handle = format_ident!("{}", kind.type_name());
                let item = self
                    .argument()
                    .ok_or_else(|| named("a handle names the type it yields"))?;
                Ok(quote!(-> ::api_bones_sdk::lane::#handle<#item>))
            }
            Return::Object { name, .. } => {
                let proxied = proxied(quote!(#ty), &format_ident!("{name}"));
                Ok(quote!(-> #proxied))
            }
            _ => Ok(quote!(-> #ty)),
        }
    }

    /// The call of the real client, as the arm where no lane is installed.
    fn direct(&self) -> TokenStream {
        let method = &self.member.ident;
        let item = match self.home {
            Home::Impl(self_ty) => quote!(<#self_ty>::#method),
            Home::Module(_) => quote!(self::#method),
        };
        let args = self
            .member
            .inputs
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                if self.object_param(index).is_some() {
                    quote!(#name.0.real())
                } else {
                    quote!(#name)
                }
            });
        let call = match self.export.shape {
            Shape::Method => quote!(__client.#method(#(#args),*)),
            Shape::Function => quote!(#item(#(#args),*)),
            Shape::Constant => item,
        };
        let call = if self.member.asyncness {
            quote!(#call.await)
        } else {
            call
        };
        match &self.export.ret {
            Return::Handle { .. } => quote!(::api_bones_sdk::lane::Handle::Direct(#call)),
            Return::Object { name, error } => {
                let proxy = format_ident!("{name}Proxy");
                if error.is_some() {
                    quote!(#call.map(|__object| #proxy(::api_bones_sdk::lane::Client::Direct(__object))))
                } else {
                    quote!(#proxy(::api_bones_sdk::lane::Client::Direct(#call)))
                }
            }
            _ => call,
        }
    }

    /// The call across the lane, as the answer it gets: the client opens first
    /// when this is its first call. The objects the export takes are named in
    /// the call.
    fn raw(&self, export: &str) -> TokenStream {
        let objects = !self.objects().is_empty();
        if !self.hosts().is_empty() {
            let objects = if objects {
                quote!(__objects)
            } else {
                quote!(::std::vec::Vec::new())
            };
            return quote!(__remote.call_hosts_blocking(#export, __args, #objects, __hosts));
        }
        match (self.member.asyncness, objects) {
            (true, false) => quote!(__remote.call(#export, __args).await),
            (true, true) => quote!(__remote.call_objects(#export, __args, __objects).await),
            (false, false) => quote!(__remote.call_blocking(#export, __args)),
            (false, true) => quote!(__remote.call_objects_blocking(#export, __args, __objects)),
        }
    }

    /// The arm that crosses the lane: the encoded arguments, then the call by
    /// the kind of the export. The remote reads the call's context itself, as
    /// the call starts.
    fn lane(&self) -> syn::Result<TokenStream> {
        let export = export_name(self.service, &self.client.ty, &self.export.method)
            .map_err(|error| named(&error))?;
        let args = self.args()?;
        let decode = self.decode()?;
        let objects = self.objects();
        let raw = self.raw(&export);
        let (held, hosts): (Vec<_>, Vec<_>) = self.hosts().into_iter().unzip();
        let call = match &self.export.ret {
            Return::Handle { kind, .. } if !objects.is_empty() && !kind.is_async() => {
                return Err(named(
                    "an export that takes an object returns no list or batch handle: it answers a message, a scalar, an object or a stream",
                ));
            }
            Return::Handle { kind, .. } if kind.is_async() && !objects.is_empty() => {
                quote!(__remote.open_objects(#export, __args, __objects, #decode).await)
            }
            Return::Handle { kind, .. } if kind.is_async() => {
                quote!(__remote.open(#export, __args, #decode).await)
            }
            Return::Handle { .. } => {
                quote!(__remote.open_blocking(#export, __args, #decode))
            }
            Return::Result { .. }
                if self.member.asyncness && objects.is_empty() && hosts.is_empty() =>
            {
                quote! {
                    __remote
                        .call_value(#export, __args)
                        .await
                        .and_then(|__bytes| #decode(&__bytes))
                }
            }
            Return::Result { .. } => quote! {
                __remote
                    .bytes(#raw)
                    .and_then(|__bytes| #decode(&__bytes))
            },
            Return::Unit | Return::Value(_) | Return::Optional(_) => quote! {
                __remote
                    .bytes(#raw)
                    .and_then(|__bytes| #decode(&__bytes))
                    .unwrap_or_else(|__error| {
                        ::core::panic!("lane call {} failed: {__error}", #export)
                    })
            },
            Return::Object { name, error } => {
                let proxy = format_ident!("{name}Proxy");
                let kept = quote!(__remote.kept(#name, #raw).map(#proxy));
                if error.is_some() {
                    kept
                } else {
                    quote! {
                        #kept.unwrap_or_else(|__error| {
                            ::core::panic!("lane call {} failed: {__error}", #export)
                        })
                    }
                }
            }
        };
        let objects = (!objects.is_empty()).then(|| {
            quote! {
                let __objects = ::std::vec![#(#objects.0.object_id()),*];
            }
        });
        let hosts = (!hosts.is_empty()).then(|| {
            let held = held.into_iter().flatten();
            quote! {
                #(#held)*
                let __hosts = ::std::vec![#(#hosts),*];
            }
        });
        Ok(quote! {
            let __args = #args;
            #objects
            #hosts
            #call
        })
    }

    /// The expression for the bytes of the arguments message: each parameter
    /// is the field it is named after, a reference owned first and a message
    /// set in its field, and a message taken whole is encoded as itself.
    fn args(&self) -> syn::Result<TokenStream> {
        let private = private();
        let message = match &self.export.args {
            Wire::Empty => return Ok(quote!(::std::vec::Vec::new())),
            Wire::Message(message) => self.messages.path(message)?,
            Wire::Wrapper(_) => {
                return Err(named(&format!(
                    "export `{}`: its arguments arrive as a message of its own",
                    self.export.method
                )));
            }
        };
        let params = self.export.input.params();
        let names = self.member.inputs.iter().map(|(name, _)| name);
        if let Input::Message(param) = &self.export.input {
            let name = names.clone().next();
            return Ok(if param.by_ref {
                quote!(#private::encode_message(#name))
            } else {
                quote!(#private::encode_message(&#name))
            });
        }
        let types = self.member.inputs.iter().map(|(_, ty)| ty);
        let fields = names
            .zip(types)
            .zip(params)
            .filter(|(_, param)| param.is_field())
            .map(|((name, ty), param): ((&Ident, &Type), &Param)| {
                let owned = if param.by_ref {
                    quote!(::std::borrow::ToOwned::to_owned(#name))
                } else {
                    quote!(#name)
                };
                if is_message(ty) {
                    quote!(#name: ::core::convert::Into::into(::core::option::Option::Some(#owned)))
                } else if param.by_ref {
                    quote!(#name: #owned)
                } else {
                    owned
                }
            });
        Ok(quote! {
            #private::encode_message(&#message {
                #(#fields,)*
                ..::core::default::Default::default()
            })
        })
    }

    /// The function that decodes the bytes the lane returns for this export.
    fn decode(&self) -> syn::Result<TokenStream> {
        let private = private();
        match &self.export.ret {
            Return::Unit => Ok(quote!(#private::decode_empty)),
            Return::Value(wire) => decode_of(self.messages, wire, self.member.output.as_ref()),
            Return::Optional(_) => {
                let item = self.argument();
                Ok(quote!(#private::decode_optional::<#item>))
            }
            Return::Result { ok, .. } => decode_of(self.messages, ok, self.argument().as_ref()),
            Return::Handle { kind, item } => {
                let each = decode_of(self.messages, item, self.argument().as_ref())?;
                Ok(match kind {
                    HandleKind::List => {
                        quote!(|__bytes: &[u8]| #private::decode_page(__bytes, #each))
                    }
                    HandleKind::Batch => {
                        quote!(|__bytes: &[u8]| #private::decode_batch_chunk(__bytes, #each))
                    }
                    HandleKind::Stream => each,
                })
            }
            Return::Object { .. } => Ok(TokenStream::new()),
        }
    }
}

/// Whether a parameter of type `ty`, borrowed or owned, is a message.
fn is_message(ty: &Type) -> bool {
    let value = match ty {
        Type::Reference(reference) => &*reference.elem,
        _ => ty,
    };
    matches!(classify_wire(value, "a parameter"), Ok(Wire::Message(_)))
}

/// The function that reads one value of `wire` from its message's bytes; `ty`
/// is the Rust type of a scalar's wrapper, and `messages` how a message is
/// named.
fn decode_of(messages: &Messages, wire: &Wire, ty: Option<&Type>) -> syn::Result<TokenStream> {
    let private = private();
    Ok(match wire {
        Wire::Empty => quote!(#private::decode_empty),
        Wire::Wrapper(_) => quote!(#private::decode_wrapped::<#ty>),
        Wire::Message(message) => {
            let path = messages.path(message)?;
            quote!(#private::decode_strict::<#path>)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{TEST_ONLY_CLIENT, expand_first_impl, flat};
    use crate::wasm::Home;
    use api_bones_sdk_model::{ErrorRef, Model};

    const SOURCE: &str = r#"
        #[client(surface = "s", proto = generated::contract::sdk::v1)]
        impl NumbersClient {
            pub fn from_host(
                base_url: String,
                host: JsValue,
                options: generated::contract::sdk::v1::NumbersOptions,
            ) -> Result<Self, Error> { body() }
            #[export]
            pub async fn get(&self, id: String) -> Result<generated::contract::v1::Widget, Error> { body() }
            #[export]
            pub async fn clear(&self) -> Result<(), Error> { body() }
            #[export]
            pub async fn count(&self, limit: &str) -> Result<u32, Error> { body() }
            #[export]
            pub fn list(&self, page_size: Option<u32>) -> ListCall<generated::contract::sdk::v1::Number> { body() }
            #[export]
            pub fn batch(&self, ids: Vec<String>) -> Batch<generated::contract::v1::Widget> { body() }
            #[export]
            pub async fn watch(&self, ticks: u32) -> Stream<generated::contract::v1::Tick> { body() }
            #[export(sync)]
            pub fn label(&self, kind: &str) -> String { body() }
            #[export(sync)]
            pub fn reset(&self) { body() }
            #[export(sync)]
            pub fn check(&self) -> Result<(), Error> { body() }
            #[export(sync)]
            pub fn clamp(value: u32, low: u32, high: u32) -> u32 { body() }
            #[export(sync)]
            pub const MAX_PAGE_SIZE: u32 = 1000;
            #[export(sync, args = generated::contract::v1::Inspect)]
            pub fn inspect(&self, request: &Inspect) -> String { body() }
            #[export(args = generated::contract::v1::Echo)]
            pub async fn echo(&self, request: generated::contract::v1::Echo) -> Result<generated::contract::v1::Echo, Error> { body() }
        }
    "#;

    fn built_from(source: &str, change: impl FnOnce(&mut Client)) -> syn::Result<TokenStream> {
        expand_first_impl(source, change, |client, home, members| {
            let Home::Impl(self_ty) = home else {
                panic!("an impl is expanded");
            };
            expand_with("api-bones", client, self_ty, members, &Extras::default())
        })
    }

    fn text() -> String {
        flat(&built_from(SOURCE, |_| {}).expect("expanded"))
    }

    /// The text of the function named `name`, up to the next public item.
    fn function(text: &str, name: &str) -> String {
        let start = [format!("pubfn{name}("), format!("pubasyncfn{name}(")]
            .iter()
            .find_map(|needle| text.find(needle))
            .unwrap_or_else(|| panic!("no function {name}: {text}"));
        let rest = &text[start..];
        let end = rest[3..].find("pub").map_or(rest.len(), |end| end + 3);
        rest[..end].to_owned()
    }

    #[test]
    fn a_constructor_opens_the_proxy_over_the_argument_proxy_on_either_arm() {
        let target = crate::common::expand_opened(false);
        assert!(
            target.contains("pubfnover_session(arg:&crate::session::SessionClientProxy)->AccessClientProxy{matcharg.lane_client(){"),
            "{target}"
        );
        assert!(
            target.contains(
                "::api_bones_sdk::lane::Client::Direct(__client)=>{AccessClientProxy(::api_bones_sdk::lane::Client::Direct(<AccessClient>::over_session(__client)))}"
            ),
            "{target}"
        );
        assert!(
            target.contains(
                "::api_bones_sdk::lane::Client::Lane(__remote)=>{AccessClientProxy(__remote.kept(\"AccessClient\",__remote.call_blocking(\"svc__AccessClient__over_session\",::std::vec::Vec::new())).unwrap_or_else(|__error|{::core::panic!(\"lanecall{}failed:{__error}\",\"svc__AccessClient__over_session\")}),)}"
            ),
            "{target}"
        );
        assert!(!target.contains("lane_client(&self)"), "{target}");
    }

    #[test]
    fn only_a_shared_proxy_lends_its_lane_client() {
        let shared = crate::common::expand_opened(true);
        assert!(
            shared.contains("pub(crate)fnlane_client(&self)->&::api_bones_sdk::lane::Client<SessionClient>{&self.0}"),
            "{shared}"
        );
        assert!(
            shared.contains(
                "pubstructSessionClientProxy(::api_bones_sdk::lane::Client<SessionClient>);"
            ),
            "{shared}"
        );
    }

    #[test]
    fn the_proxy_is_gated_on_the_lane_the_native_binding_and_not_wasm() {
        let text = text();
        assert!(
            text.starts_with(
                "#[cfg(all(feature=\"testkit\",feature=\"uniffi\",not(target_arch=\"wasm32\")))]#[derive(::core::clone::Clone)]pubstructNumbersClientProxy(::api_bones_sdk::lane::Client<NumbersClient>);"
            ),
            "{text}"
        );
        assert!(text.contains("#[cfg(all(feature=\"testkit\",feature=\"uniffi\",not(target_arch=\"wasm32\")))]implNumbersClientProxy{"), "{text}");
    }

    #[test]
    fn the_proxy_of_a_test_only_export_compiles_only_with_its_own_feature() {
        let text = flat(&built_from(TEST_ONLY_CLIENT, |_| {}).expect("expanded"));
        assert!(
            text.contains("#[cfg(feature=\"seed\")]pubfnseeded("),
            "{text}"
        );
        assert_eq!(text.matches("feature=\"seed\"").count(), 1, "{text}");
    }

    #[test]
    fn the_expansion_is_valid_rust() {
        syn::parse2::<syn::File>(built_from(SOURCE, |_| {}).expect("expanded")).expect("a file");
    }

    #[test]
    fn the_constructor_opens_the_lane_client_over_the_real_constructor() {
        let text = text();
        assert!(
            text.contains("pubfnnew(base_url:&::core::primitive::str,env:::api_bones_sdk::call::CallEnv,)->::core::result::Result<Self,::api_bones_sdk::Error>{::api_bones_sdk::lane::Client::open(\"NumbersClient\",base_url,env,<NumbersClient>::new).map(Self)}"),
            "{text}"
        );
    }

    #[test]
    fn a_client_with_options_gets_with_options_that_encodes_them_for_the_lane() {
        let text = text();
        assert!(
            text.contains("pubfnwith_options<E>(self,options:&generated::contract::sdk::v1::NumbersOptions,direct:impl::core::ops::FnOnce(NumbersClient,&generated::contract::sdk::v1::NumbersOptions)->::core::result::Result<NumbersClient,E>,)->::core::result::Result<Self,E>{self.0.with_options(::api_bones_sdk::__private::encode_message(options),|__client,_|{direct(__client,options)}).map(Self)}"),
            "{text}"
        );
    }

    #[test]
    fn a_client_without_options_has_no_with_options() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn label(&self) -> String { body() } }";
        let text = flat(&built_from(source, |_| {}).expect("expanded"));
        assert!(!text.contains("with_options"), "{text}");
    }

    #[test]
    fn an_async_unary_export_decodes_a_message_from_the_lane() {
        let get = function(&text(), "get");
        assert!(
            get.starts_with(
                "pubasyncfnget(&self,id:String)->Result<generated::contract::v1::Widget,Error>{"
            ),
            "{get}"
        );
        assert!(
            get.contains(
                "::api_bones_sdk::lane::Client::Direct(__client)=>{__client.get(id).await}"
            ),
            "{get}"
        );
        assert!(
            get.contains("::api_bones_sdk::lane::Client::Lane(__remote)=>{"),
            "{get}"
        );
        assert!(
            get.contains("let__args=::api_bones_sdk::__private::encode_message(&generated::contract::sdk::v1::GetArgs{id,..::core::default::Default::default()});__remote.call_value(\"api_bones__NumbersClient__get\",__args).await.and_then(|__bytes|::api_bones_sdk::__private::decode_strict::<generated::contract::v1::Widget>(&__bytes))"),
            "{get}"
        );
    }

    #[test]
    fn the_remote_reads_the_context_so_the_generated_code_never_names_it() {
        let text = text();
        assert!(!text.contains("CallCtx"), "{text}");
        assert!(!text.contains("__ctx"), "{text}");
    }

    #[test]
    fn a_unit_result_decodes_the_empty_message() {
        let clear = function(&text(), "clear");
        assert!(
            clear.contains("let__args=::std::vec::Vec::new();"),
            "{clear}"
        );
        assert!(
            clear.contains("__remote.call_value(\"api_bones__NumbersClient__clear\",__args).await.and_then(|__bytes|::api_bones_sdk::__private::decode_empty(&__bytes))"),
            "{clear}"
        );
    }

    #[test]
    fn a_scalar_result_decodes_its_wrapper_and_a_reference_parameter_is_owned() {
        let count = function(&text(), "count");
        assert!(
            count.contains("CountArgs{limit:::std::borrow::ToOwned::to_owned(limit),..::core::default::Default::default()}"),
            "{count}"
        );
        assert!(
            count.contains("::api_bones_sdk::__private::decode_wrapped::<u32>(&__bytes))"),
            "{count}"
        );
    }

    #[test]
    fn a_list_export_is_a_plain_function_over_a_lane_page_handle() {
        let list = function(&text(), "list");
        assert!(
            list.starts_with("pubfnlist(&self,page_size:Option<u32>)->::api_bones_sdk::lane::ListCall<generated::contract::sdk::v1::Number>{"),
            "{list}"
        );
        assert!(
            list.contains("{::api_bones_sdk::lane::Handle::Direct(__client.list(page_size))}"),
            "{list}"
        );
        assert!(
            list.contains("__remote.open_blocking(\"api_bones__NumbersClient__list\",__args,|__bytes:&[u8]|::api_bones_sdk::__private::decode_page(__bytes,::api_bones_sdk::__private::decode_strict::<generated::contract::sdk::v1::Number>))"),
            "{list}"
        );
        assert!(!list.contains(".await"), "{list}");
    }

    #[test]
    fn a_batch_export_decodes_chunks_of_results() {
        let batch = function(&text(), "batch");
        assert!(
            batch.contains("->::api_bones_sdk::lane::Batch<generated::contract::v1::Widget>{"),
            "{batch}"
        );
        assert!(
            batch.contains("__remote.open_blocking(\"api_bones__NumbersClient__batch\",__args,|__bytes:&[u8]|::api_bones_sdk::__private::decode_batch_chunk(__bytes,::api_bones_sdk::__private::decode_strict::<generated::contract::v1::Widget>))"),
            "{batch}"
        );
    }

    #[test]
    fn a_stream_export_stays_async_and_opens_its_handle_with_an_await() {
        let watch = function(&text(), "watch");
        assert!(
            watch.contains("pubasyncfnwatch(&self,ticks:u32)->::api_bones_sdk::lane::Stream<generated::contract::v1::Tick>{"),
            "{watch}"
        );
        assert!(
            watch.contains("::api_bones_sdk::lane::Handle::Direct(__client.watch(ticks).await)"),
            "{watch}"
        );
        assert!(
            watch.contains("__remote.open(\"api_bones__NumbersClient__watch\",__args,::api_bones_sdk::__private::decode_strict::<generated::contract::v1::Tick>).await"),
            "{watch}"
        );
    }

    #[test]
    fn a_sync_export_with_a_result_blocks_for_it_and_a_plain_one_reads_the_value() {
        let text = text();
        let check = function(&text, "check");
        assert!(
            check.contains("__remote.bytes(__remote.call_blocking(\"api_bones__NumbersClient__check\",__args)).and_then(|__bytes|::api_bones_sdk::__private::decode_empty(&__bytes))}"),
            "{check}"
        );
        assert!(!check.contains("unwrap_or_else"), "{check}");
        assert!(!check.contains(".await"), "{check}");
        let label = function(&text, "label");
        assert!(
            label.contains("__remote.bytes(__remote.call_blocking(\"api_bones__NumbersClient__label\",__args)).and_then(|__bytes|::api_bones_sdk::__private::decode_wrapped::<String>(&__bytes)).unwrap_or_else(|__error|{::core::panic!("),
            "{label}"
        );
        assert!(
            label.contains(",\"api_bones__NumbersClient__label\")}"),
            "{label}"
        );
        let reset = function(&text, "reset");
        assert!(reset.contains("pubfnreset(&self,){"), "{reset}");
        assert!(
            reset.contains("__remote.bytes(__remote.call_blocking(\"api_bones__NumbersClient__reset\",__args)).and_then(|__bytes|::api_bones_sdk::__private::decode_empty(&__bytes)).unwrap_or_else("),
            "{reset}"
        );
    }

    #[test]
    fn a_static_function_picks_its_arm_from_the_installed_lane() {
        let clamp = function(&text(), "clamp");
        assert!(
            clamp.contains("pubfnclamp(value:u32,low:u32,high:u32)->u32{match::api_bones_sdk::lane::current(){::core::option::Option::None=>{<NumbersClient>::clamp(value,low,high)}::core::option::Option::Some(__lane)=>{let__remote=::api_bones_sdk::lane::Remote::statics(__lane,\"NumbersClient\");let__args="),
            "{clamp}"
        );
        assert!(
            clamp.contains("ClampArgs{value,low,high,..::core::default::Default::default()}"),
            "{clamp}"
        );
        assert!(!clamp.contains("&self"), "{clamp}");
    }

    #[test]
    fn a_constant_becomes_a_lower_case_function_routed_through_the_lane() {
        let max = function(&text(), "max_page_size");
        assert!(max.contains("pubfnmax_page_size()->u32{"), "{max}");
        assert!(max.contains("=>{<NumbersClient>::MAX_PAGE_SIZE}"), "{max}");
        assert!(
            max.contains("__remote.bytes(__remote.call_blocking(\"api_bones__NumbersClient__MAX_PAGE_SIZE\",__args)).and_then(|__bytes|::api_bones_sdk::__private::decode_wrapped::<u32>(&__bytes))"),
            "{max}"
        );
        assert!(
            max.contains(
                "Remote::statics(__lane,\"NumbersClient\");let__args=::std::vec::Vec::new();"
            ),
            "{max}"
        );
    }

    #[test]
    fn a_message_taken_whole_is_encoded_as_itself() {
        let text = text();
        let echo = function(&text, "echo");
        assert!(
            echo.contains("let__args=::api_bones_sdk::__private::encode_message(&request);"),
            "{echo}"
        );
        let inspect = function(&text, "inspect");
        assert!(
            inspect.contains("let__args=::api_bones_sdk::__private::encode_message(request);"),
            "{inspect}"
        );
        assert!(!inspect.contains("InspectArgs"), "{inspect}");
    }

    #[test]
    fn a_message_field_of_the_arguments_is_set_and_a_scalar_is_not() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn pick(&self, tag: &str, held: &generated::contract::v1::Widget, next: generated::contract::v1::Widget) -> String { body() } }";
        let text = flat(&built_from(source, |_| {}).expect("expanded"));
        assert!(
            text.contains(
                "encode_message(&generated::contract::sdk::v1::PickArgs{tag:::std::borrow::ToOwned::to_owned(tag),held:::core::convert::Into::into(::core::option::Option::Some(::std::borrow::ToOwned::to_owned(held))),next:::core::convert::Into::into(::core::option::Option::Some(next)),..::core::default::Default::default()})"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_named_error_is_a_gated_compile_error() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export] pub async fn get(&self, id: String) -> Result<generated::contract::v1::Widget, Error> { body() } }";
        let text = flat(
            &built_from(source, |client| {
                client.exports[0].ret = Return::Result {
                    ok: Wire::Empty,
                    error: ErrorRef::Named("CError".to_owned()),
                };
            })
            .expect("expanded"),
        );
        assert!(
            text.starts_with("#[cfg(all(feature=\"testkit\",feature=\"uniffi\",not(target_arch=\"wasm32\")))]::core::compile_error!("),
            "{text}"
        );
        assert!(text.contains("`C::get`returns`Result<_,CError>`"), "{text}");
        assert!(!text.contains("structCProxy"), "{text}");
    }

    #[test]
    fn arguments_that_arrive_as_a_scalar_wrapper_are_refused() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn label(&self, kind: &str) -> String { body() } }";
        let error = built_from(source, |client| {
            client.exports[0].args = Wire::Wrapper(api_bones_sdk_model::Wrapper::String);
        })
        .expect_err("refused");
        assert!(error.to_string().contains("export `label`"), "{error}");
    }

    #[test]
    fn a_handle_without_a_type_argument_is_refused() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn list(&self) -> String { body() } }";
        let error = built_from(source, |client| {
            client.exports[0].ret = Return::Handle {
                kind: HandleKind::List,
                item: Wire::Empty,
            };
        })
        .expect_err("refused");
        assert!(error.to_string().contains("names the type"), "{error}");
    }

    #[test]
    fn a_service_name_the_wasm_export_refuses_is_refused() {
        let file: syn::File = syn::parse_str(
            "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn label(&self) -> String { body() } }",
        )
        .expect("a file");
        let model = Model::from_files([&file]).expect("a model");
        let syn::Item::Impl(item) = &file.items[0] else {
            panic!("an impl");
        };
        let members = [Member::of_fn(&syn::parse_quote!(fn label(&self) -> String))];
        let error = expand_with(
            "a__b",
            &model.clients[0],
            &item.self_ty,
            &members,
            &Extras::default(),
        )
        .expect_err("refused");
        assert!(error.to_string().contains("__"), "{error}");
    }

    #[test]
    fn an_options_message_that_is_no_path_is_refused() {
        let source = "#[client(surface = \"s\", proto = generated::contract::sdk::v1)] impl C { #[export(sync)] pub fn label(&self) -> String { body() } }";
        let error = built_from(source, |client| {
            client.options = Some(api_bones_sdk_model::ProtoRef {
                path: "not a path".to_owned(),
                full_name: "a.B".to_owned(),
            });
        })
        .expect_err("refused");
        assert_ne!(error.to_string(), "");
    }

    const HOSTED: &str = r#"
        #[client(host, proto = pb)]
        pub trait Claims: MaybeSend + MaybeSync {
            #[export(sync)]
            fn allows(&self, subject: &str, at: i64) -> bool;
            #[export(sync)]
            fn knows(&self, tag: Vec<u8>) -> Result<bool, HostUnavailable>;
            #[export(sync)]
            fn proof(&self) -> HostBytes<'_>;
            #[export(sync)]
            fn anchors(&self) -> HostMessage<'_, pb::Anchors>;
        }
        #[client(surface = "s", proto = pb)]
        impl C {
            #[export(sync)]
            pub fn take(&self, claims: &dyn traits::Claims, id: String) -> Result<(), Error> { body() }
            #[export(sync)]
            pub fn keep(&self, claims: Arc<dyn Claims>) -> Result<(), Error> { body() }
        }
    "#;

    #[test]
    fn an_export_with_a_host_parameter_gets_a_shell_that_crosses_the_host() {
        let text = flat(&built_from(HOSTED, |_| {}).expect("expanded"));
        let take = function(&text, "take");
        assert!(
            take.contains(
                "::api_bones_sdk::lane::Client::Direct(__client)=>{__client.take(claims,id)}"
            ),
            "{take}"
        );
        assert!(
            take.contains(
                "encode_message(&pb::TakeArgs{id,..::core::default::Default::default()})"
            ),
            "{take}"
        );
        assert!(
            take.contains("let__host_claims=traits::__LaneHostClaims(claims);let__hosts=::std::vec![::api_bones_sdk::lane::Host::Borrowed(&__host_claims)];"),
            "{take}"
        );
        assert!(
            take.contains("__remote.call_hosts_blocking(\"api_bones__C__take\",__args,::std::vec::Vec::new(),__hosts)"),
            "{take}"
        );
        let keep = function(&text, "keep");
        assert!(
            keep.contains("::api_bones_sdk::lane::Host::Retained(::std::sync::Arc::new(__LaneHostClaims(claims)))"),
            "{keep}"
        );
        assert!(
            keep.contains("__remote.call_hosts_blocking(\"api_bones__C__keep\",__args,::std::vec::Vec::new(),__hosts)"),
            "{keep}"
        );
        assert!(!keep.contains("call_value"), "{keep}");
        assert!(!text.contains("compile_error"), "{text}");
    }

    #[test]
    fn a_sync_export_with_a_host_parameter_returns_no_handle() {
        let source = r#"
            #[client(surface = "s", proto = pb)]
            impl C {
                #[export(sync)]
                pub fn walk(&self, claims: Arc<dyn Claims>) -> ListCall<pb::Number> { body() }
            }
        "#;
        let file: syn::File = syn::parse_str(source).expect("a file");
        let error = Model::from_files([&file]).expect_err("refused");
        assert!(
            error
                .to_string()
                .contains("a sync export never returns a handle"),
            "{error}"
        );
    }

    #[test]
    fn a_host_trait_gets_a_dispatcher_that_decodes_calls_and_answers_each_method() {
        let file: syn::File = syn::parse_str(HOSTED).expect("a file");
        let Item::Trait(item) = &file.items[0] else {
            panic!("a trait");
        };
        let model = Model::from_files([&file]).expect("a model");
        let tokens = host_dispatcher(item, &model.hosts[0]).expect("expanded");
        syn::parse2::<syn::File>(tokens.clone()).expect("valid Rust");
        let text = flat(&tokens);
        assert!(
            text.contains("pubstruct__LaneHostClaims<__T>(pub__T);"),
            "{text}"
        );
        assert!(
            text.contains("\"allows\"=>match::api_bones_sdk::__private::decode_strict::<pb::AllowsArgs>(__args){::core::result::Result::Ok(pb::AllowsArgs{subject,at,..})=>{::core::result::Result::Ok(::api_bones_sdk::lane::HostReply::Held(__host.allows(&subject,at)))}"),
            "{text}"
        );
        assert!(
            text.contains("match__host.knows(tag){::core::result::Result::Ok(__held)=>::api_bones_sdk::lane::HostReply::Held(__held),::core::result::Result::Err(_)=>::api_bones_sdk::lane::HostReply::Unavailable,}"),
            "{text}"
        );
        assert!(
            text.contains("match__host.proof().await{::core::result::Result::Ok(__bytes)=>::api_bones_sdk::lane::HostReply::Bytes(__bytes),"),
            "{text}"
        );
        assert!(
            text.contains("match__host.anchors().await{::core::result::Result::Ok(__message)=>{::api_bones_sdk::lane::HostReply::Bytes(::api_bones_sdk::__private::encode_message(&__message))}::core::result::Result::Err(_)=>::api_bones_sdk::lane::HostReply::Unavailable,}"),
            "{text}"
        );
        assert!(text.contains("`Claims`hasnomethod"), "{text}");
    }

    #[test]
    fn a_pattern_parameter_is_not_a_named_input() {
        let sig: syn::Signature = syn::parse_quote!(fn f(&self, (a, b): (u32, u32), c: u32));
        let member = Member::of_fn(&sig);
        assert_eq!(member.inputs.len(), 1);
        assert_eq!(member.params.len(), 1);
        assert!(!member.asyncness);
        let constant = Member::of_const(&syn::parse_quote!(MAX), &syn::parse_quote!(u32));
        assert!(constant.inputs.is_empty() && !constant.asyncness);
    }

    const OBJECT_CLIENT: &str = concat!(
        crate::common::widgets_client!(
            r#"
            #[export(sync)]
            pub fn first_label(&self) -> Label { body() }
            #[export(sync)]
            pub fn live_views(&self) -> u32 { body() }"#
        ),
        r#"
        #[client(object)]
        pub struct WidgetView;
        #[client(object)]
        pub struct Label;
    "#
    );

    #[test]
    fn an_export_that_returns_an_object_answers_with_the_objects_proxy() {
        let text = flat(&built_from(OBJECT_CLIENT, |_| {}).expect("expanded"));
        assert!(text.contains("pubstructWidgetsClientProxy("), "{text}");
        let open = function(&text, "open_view");
        assert!(
            open.starts_with(
                "pubasyncfnopen_view(&self,id:String)->Result<WidgetViewProxy,Error>{"
            ),
            "{open}"
        );
        assert!(
            open.contains("::api_bones_sdk::lane::Client::Direct(__client)=>{__client.open_view(id).await.map(|__object|WidgetViewProxy(::api_bones_sdk::lane::Client::Direct(__object)))}"),
            "{open}"
        );
        assert!(
            open.contains("__remote.kept(\"WidgetView\",__remote.call(\"api_bones__WidgetsClient__open_view\",__args).await).map(WidgetViewProxy)}"),
            "{open}"
        );
        assert!(!open.contains("__objects"), "{open}");
        assert!(!text.contains("compile_error"), "{text}");
    }

    #[test]
    fn a_sync_export_that_returns_an_object_blocks_for_it_and_wraps_the_real_one() {
        let text = flat(&built_from(OBJECT_CLIENT, |_| {}).expect("expanded"));
        let first = function(&text, "first_label");
        assert!(
            first.starts_with("pubfnfirst_label(&self,)->LabelProxy{"),
            "{first}"
        );
        assert!(
            first.contains(
                "=>{LabelProxy(::api_bones_sdk::lane::Client::Direct(__client.first_label()))}"
            ),
            "{first}"
        );
        assert!(
            first.contains("__remote.kept(\"Label\",__remote.call_blocking(\"api_bones__WidgetsClient__first_label\",__args)).map(LabelProxy).unwrap_or_else(|__error|{::core::panic!("),
            "{first}"
        );
    }

    #[test]
    fn an_object_parameter_is_the_proxy_the_real_object_or_an_id_in_the_call() {
        let text = flat(&built_from(OBJECT_CLIENT, |_| {}).expect("expanded"));
        let same = function(&text, "same_widget");
        assert!(
            same.starts_with(
                "pubfnsame_widget(&self,a:&WidgetViewProxy,b:&WidgetViewProxy)->bool{"
            ),
            "{same}"
        );
        assert!(
            same.contains("=>{__client.same_widget(a.0.real(),b.0.real())}"),
            "{same}"
        );
        assert!(
            same.contains("let__args=::std::vec::Vec::new();let__objects=::std::vec![a.0.object_id(),b.0.object_id()];"),
            "{same}"
        );
        assert!(
            same.contains("__remote.bytes(__remote.call_objects_blocking(\"api_bones__WidgetsClient__same_widget\",__args,__objects))"),
            "{same}"
        );
    }

    #[test]
    fn an_object_parameter_is_no_field_of_the_arguments_message() {
        let source = concat!(
            crate::common::widgets_client!(
                r#"
                #[export]
                pub async fn pin(&self, view: &WidgetView, tag: String) -> Result<(), Error> { body() }"#
            ),
            r#"
            #[client(object)]
            pub struct WidgetView;
            "#
        );
        let text = flat(&built_from(source, |_| {}).expect("expanded"));
        let pin = function(&text, "pin");
        assert!(
            pin.contains("PinArgs{tag,..::core::default::Default::default()}"),
            "{pin}"
        );
        assert!(
            pin.contains("__remote.bytes(__remote.call_objects(\"api_bones__WidgetsClient__pin\",__args,__objects).await).and_then(|__bytes|::api_bones_sdk::__private::decode_empty(&__bytes))"),
            "{pin}"
        );
        assert!(pin.contains("::std::vec![view.0.object_id()]"), "{pin}");
    }

    #[test]
    fn an_export_that_takes_an_object_may_return_a_stream_and_no_other_handle() {
        let source = concat!(
            crate::common::widgets_client!(
                r#"
                #[export]
                pub async fn parts(&self, view: &WidgetView) -> Stream<generated::contract::sdk::v1::Number> { body() }"#
            ),
            r#"
            #[client(object)]
            pub struct WidgetView;
            "#
        );
        let text = flat(&built_from(source, |_| {}).expect("expanded"));
        let parts = function(&text, "parts");
        assert!(
            parts.contains("let__objects=::std::vec![view.0.object_id()];"),
            "{parts}"
        );
        assert!(
            parts.contains("__remote.open_objects(\"api_bones__WidgetsClient__parts\",__args,__objects,::api_bones_sdk::__private::decode_strict::<generated::contract::sdk::v1::Number>).await"),
            "{parts}"
        );
    }

    #[test]
    fn an_export_that_takes_an_object_cannot_return_a_list_or_a_batch() {
        let source = concat!(
            crate::common::widgets_client!(
                r#"
                #[export]
                pub fn parts(&self, view: &WidgetView) -> ListCall<generated::contract::sdk::v1::Number> { body() }"#
            ),
            r#"
            #[client(object)]
            pub struct WidgetView;
            "#
        );
        let error = built_from(source, |_| {}).expect_err("refused");
        assert!(error.to_string().contains("takes an object"), "{error}");
    }

    #[test]
    fn an_object_type_has_a_public_proxy_over_the_lane_client() {
        let text = flat(&object(&format_ident!("WidgetView")));
        assert!(
            text.contains(
                "pubstructWidgetViewProxy(pub::api_bones_sdk::lane::Client<WidgetView>);"
            ),
            "{text}"
        );
        assert!(text.starts_with("#[cfg(all(feature=\"testkit\""), "{text}");
        assert!(!text.contains("derive"), "{text}");
    }

    #[test]
    fn the_impl_of_an_object_gets_the_exports_and_no_constructor_or_new_type() {
        let source = r#"
            #[client(object, surface = "s")]
            impl WidgetView {
                #[export(sync)]
                pub fn name(&self) -> String { body() }
                #[export(sync)]
                pub fn label(&self) -> Label { body() }
                #[export]
                pub async fn reload(&self) -> Result<WidgetView, Error> { body() }
            }
            #[client(object)]
            pub struct Label;
            #[client(object)]
            pub struct WidgetView;
        "#;
        let text = flat(&built_from(source, |_| {}).expect("expanded"));
        assert!(text.contains("implWidgetViewProxy{"), "{text}");
        assert!(!text.contains("pubstruct"), "{text}");
        assert!(!text.contains("pubfnnew("), "{text}");
        assert!(text.contains("pubfnname(&self,)->String{"), "{text}");
        assert!(text.contains("pubfnlabel(&self,)->LabelProxy{"), "{text}");
        let reload = function(&text, "reload");
        assert!(
            reload.contains("pubasyncfnreload(&self,)->Result<WidgetViewProxy,Error>{"),
            "{reload}"
        );
        assert!(
            reload.contains("::api_bones_sdk::lane::Client::Lane(__remote)=>{let__args=::std::vec::Vec::new();__remote.kept(\"WidgetView\""),
            "{reload}"
        );
    }

    #[test]
    fn an_object_whose_export_returns_a_named_error_is_a_gated_compile_error() {
        let text = flat(
            &built_from(OBJECT_CLIENT, |client| {
                client.exports[0].ret = Return::Object {
                    name: "WidgetView".to_owned(),
                    error: Some(ErrorRef::Named("CError".to_owned())),
                };
            })
            .expect("expanded"),
        );
        assert!(
            text.contains("`WidgetsClient::open_view`returns`Result<_,CError>`"),
            "{text}"
        );
    }

    #[test]
    fn a_parameter_that_is_no_reference_to_a_plain_object_name_names_none() {
        let owned: Type = syn::parse_quote!(WidgetView);
        let pathed: Type = syn::parse_quote!(&a::WidgetView);
        let tupled: Type = syn::parse_quote!(&(u32, u32));
        let plain: Type = syn::parse_quote!(&WidgetView);
        assert!(referent(&owned).is_none());
        assert!(referent(&pathed).is_none());
        assert!(referent(&tupled).is_none());
        assert_eq!(referent(&plain).expect("named").to_string(), "WidgetView");
    }

    #[test]
    fn the_proxy_of_an_object_replaces_it_inside_groups_only_where_it_is_named() {
        let object = format_ident!("WidgetView");
        let mapped = proxied(quote!(Result<(WidgetView, Other), Error>), &object);
        assert_eq!(flat(&mapped), "Result<(WidgetViewProxy,Other),Error>");
    }

    #[test]
    fn a_module_imports_the_proxy_of_an_object_it_imports_by_name_and_nothing_else() {
        let item: ItemMod = syn::parse_str(
            "mod m { use super::{Widget, Other as O}; #[cfg(x)] use ::c::View as V; use d::*; use e::Part; }",
        )
        .expect("a module");
        let objects: BTreeSet<String> = ["Widget", "V", "Part"].map(str::to_owned).into();
        let imports: Vec<String> = object_imports(&item, &objects).iter().map(flat).collect();
        assert_eq!(
            imports,
            [
                "usesuper::WidgetProxyasWidgetProxy;",
                "#[cfg(x)]use::c::ViewProxyasVProxy;",
                "usee::PartProxyasPartProxy;",
            ]
        );
    }

    #[test]
    fn a_message_named_from_a_module_is_its_alias_beside_the_module_once() {
        let messages = Messages::Aliased {
            module: "Digits".to_owned(),
            used: RefCell::new(Vec::new()),
        };
        let message = |path: &str| ProtoRef {
            path: path.to_owned(),
            full_name: String::new(),
        };
        let first = messages.path(&message("p::v1::A")).expect("a path");
        let again = messages.path(&message("p::v1::A")).expect("a path");
        let second = messages.path(&message("q::B")).expect("a path");
        assert_eq!(flat(&first), "super::DigitsLaneMessage0");
        assert_eq!(flat(&again), "super::DigitsLaneMessage0");
        assert_eq!(flat(&second), "super::DigitsLaneMessage1");
        let aliases: Vec<String> = messages.aliases().iter().map(flat).collect();
        assert_eq!(
            aliases,
            [
                "typeDigitsLaneMessage0=p::v1::A;",
                "typeDigitsLaneMessage1=q::B;"
            ]
        );
        assert!(
            Messages::Written.aliases().is_empty(),
            "written messages need no alias"
        );
    }
}

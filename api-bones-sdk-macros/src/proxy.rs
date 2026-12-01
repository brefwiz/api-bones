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
//! - A `Result` whose error is a named type of the client cannot cross a lane,
//!   which returns the SDK's error alone; the proxy is then a gated
//!   `compile_error!`.
//!
//! Everything the code touches outside the crate is reached through
//! `api_bones_sdk::__private` and `api_bones_sdk::lane`.

use api_bones_sdk_model::{
    Client, Export, HandleKind, Input, Param, Return, Shape, Wire, export_name,
};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Ident, Type};

use crate::common::{head, private};
use crate::wasm::{Member, message_path, named};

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

/// The proxy of one client: its type, constructors and exports.
pub(crate) fn expand(
    service: &str,
    client: &Client,
    self_ty: &Type,
    members: &[Member],
) -> syn::Result<TokenStream> {
    let gate = gate();
    let named_error = client.exports.iter().find_map(|export| match &export.ret {
        Return::Result {
            error: api_bones_sdk_model::ErrorRef::Named(name),
            ..
        } => Some((export.method.as_str(), name.as_str())),
        _ => None,
    });
    if let Some((method, error)) = named_error {
        let message = format!(
            "`{}::{method}` returns `Result<_, {error}>`: a test lane carries `api_bones_sdk::Error` alone, so the export must return that",
            client.ty
        );
        return Ok(quote! {
            #gate
            ::core::compile_error!(#message);
        });
    }
    let proxy = format_ident!("{}Proxy", client.ty);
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
    let mut methods = Vec::new();
    for (export, member) in client.exports.iter().zip(members) {
        let shell = Shell {
            service,
            client,
            self_ty,
            export,
            member,
        };
        methods.push(shell.expand()?);
    }
    Ok(quote! {
        #gate
        #[derive(::core::clone::Clone)]
        pub struct #proxy(::api_bones_sdk::lane::Client<#self_ty>);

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

/// What the expansion of one export needs to know.
struct Shell<'a> {
    service: &'a str,
    client: &'a Client,
    self_ty: &'a Type,
    export: &'a Export,
    member: &'a Member,
}

impl Shell<'_> {
    fn expand(&self) -> syn::Result<TokenStream> {
        let name = self.name();
        let asyncness = self.member.asyncness.then(|| quote!(async));
        let receiver = (self.export.shape == Shape::Method).then(|| quote!(&self,));
        let inputs = self
            .member
            .inputs
            .iter()
            .map(|(name, ty)| quote!(#name: #ty));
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
        Ok(quote! {
            pub #asyncness fn #name(#receiver #(#inputs),*) #output {
                #body
            }
        })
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
            _ => Ok(quote!(-> #ty)),
        }
    }

    /// The call of the real client, as the arm where no lane is installed.
    fn direct(&self) -> TokenStream {
        let method = &self.member.ident;
        let self_ty = self.self_ty;
        let args = self.member.inputs.iter().map(|(name, _)| name);
        let call = match self.export.shape {
            Shape::Method => quote!(__client.#method(#(#args),*)),
            Shape::Function => quote!(<#self_ty>::#method(#(#args),*)),
            Shape::Constant => quote!(<#self_ty>::#method),
        };
        let call = if self.member.asyncness {
            quote!(#call.await)
        } else {
            call
        };
        if matches!(self.export.ret, Return::Handle { .. }) {
            quote!(::api_bones_sdk::lane::Handle::Direct(#call))
        } else {
            call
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
        let call = match &self.export.ret {
            Return::Handle { kind, .. } if kind.is_async() => {
                quote!(__remote.open(#export, __args, #decode).await)
            }
            Return::Handle { .. } => {
                quote!(__remote.open_blocking(#export, __args, #decode))
            }
            Return::Result { .. } if self.member.asyncness => quote! {
                __remote
                    .call_value(#export, __args)
                    .await
                    .and_then(|__bytes| #decode(&__bytes))
            },
            Return::Result { .. } => quote! {
                __remote
                    .bytes(__remote.call_blocking(#export, __args))
                    .and_then(|__bytes| #decode(&__bytes))
            },
            Return::Unit | Return::Value(_) => quote! {
                __remote
                    .bytes(__remote.call_blocking(#export, __args))
                    .and_then(|__bytes| #decode(&__bytes))
                    .unwrap_or_else(|__error| {
                        ::core::panic!("lane call {} failed: {__error}", #export)
                    })
            },
        };
        Ok(quote! {
            let __args = #args;
            #call
        })
    }

    /// The expression for the bytes of the arguments message: each parameter
    /// is the field it is named after, a reference owned first, and a message
    /// taken whole is encoded as itself.
    fn args(&self) -> syn::Result<TokenStream> {
        let private = private();
        let message = match &self.export.args {
            Wire::Empty => return Ok(quote!(::std::vec::Vec::new())),
            Wire::Message(message) => message_path(message)?,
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
        let fields = names.zip(params).map(|(name, param): (&Ident, &Param)| {
            if param.by_ref {
                quote!(#name: ::std::borrow::ToOwned::to_owned(#name))
            } else {
                quote!(#name)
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
            Return::Value(wire) => decode_of(wire, self.member.output.as_ref()),
            Return::Result { ok, .. } => decode_of(ok, self.argument().as_ref()),
            Return::Handle { kind, item } => {
                let each = decode_of(item, self.argument().as_ref())?;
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
        }
    }
}

/// The function that reads one value of `wire` from its message's bytes; `ty`
/// is the Rust type of a scalar's wrapper.
fn decode_of(wire: &Wire, ty: Option<&Type>) -> syn::Result<TokenStream> {
    let private = private();
    Ok(match wire {
        Wire::Empty => quote!(#private::decode_empty),
        Wire::Wrapper(_) => quote!(#private::decode_wrapped::<#ty>),
        Wire::Message(message) => {
            let path = message_path(message)?;
            quote!(#private::decode_strict::<#path>)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{expand_first_impl, flat};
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
            expand("api-bones", client, self_ty, members)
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
        let error =
            expand("a__b", &model.clients[0], &item.self_ty, &members).expect_err("refused");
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
}

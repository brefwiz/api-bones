// SPDX-License-Identifier: MIT
//! `#[client]`: the impl whose `#[export]` methods are the Layer 2 surface.

use api_bones_sdk_model::{Client, Model, Return, Shape};
use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::{ImplItem, Item, ItemStruct, parse_quote};

use crate::common::{finish, head, without};
use crate::proxy;
use crate::wasm::{Home, Member};
use crate::{service, uniffi, wasm};

/// The most parameters an export may have, receiver included: the count above
/// which clippy asks for fewer.
const MOST_ARGUMENTS: usize = 7;

/// The impl or module, kept as written but for the `#[export]` attributes, the
/// compile-time check that every error is an `Into<api_bones_sdk::Error>`, and
/// the wasm exports.
pub(crate) fn expand(args: TokenStream, item: TokenStream) -> TokenStream {
    expand_for(service::resolve(), args, item)
}

pub(crate) fn expand_for(
    service: syn::Result<String>,
    args: TokenStream,
    item: TokenStream,
) -> TokenStream {
    let mut parsed: Item = match syn::parse2(item) {
        Ok(parsed) => parsed,
        Err(error) => return error.to_compile_error(),
    };
    let generated = service.and_then(|service| generate(&service, args, &parsed));
    match &mut parsed {
        Item::Impl(item) => {
            for member in &mut item.items {
                match member {
                    ImplItem::Fn(function) => {
                        register_first(&function.attrs, &mut function.block);
                        function.attrs = without(&function.attrs, "export");
                    }
                    ImplItem::Const(constant) => {
                        constant.attrs = without(&constant.attrs, "export");
                    }
                    _ => {}
                }
            }
        }
        Item::Mod(item) => {
            for member in item.content.iter_mut().flat_map(|(_, items)| items) {
                match member {
                    Item::Fn(function) => {
                        register_first(&function.attrs, &mut function.block);
                        function.attrs = without(&function.attrs, "export");
                    }
                    Item::Const(constant) => constant.attrs = without(&constant.attrs, "export"),
                    _ => {}
                }
            }
        }
        Item::Struct(_) => {}
        _ => return not_a_client(&parsed),
    }
    finish(&quote!(#parsed), generated)
}

/// Makes the first statement of an `#[export]` function the crate's one-time
/// catalog registration, so it has run before any refusal renders. A crate
/// without `l2!` fails to compile on the path this names.
fn register_first(attrs: &[syn::Attribute], block: &mut syn::Block) {
    if api_bones_sdk_model::attrs::find(attrs, "export").is_some() {
        block
            .stmts
            .insert(0, parse_quote!(crate::__api_bones_l2_register();));
    }
}

fn not_a_client(item: &Item) -> TokenStream {
    syn::Error::new_spanned(
        item,
        "`#[client]` goes on an impl, an inline module or, as `#[client(object)]`, a struct",
    )
    .to_compile_error()
}

/// `#[client(<args>)]` as an attribute value, for the model to read.
fn client_attribute(args: TokenStream) -> syn::Attribute {
    syn::Attribute {
        pound_token: syn::token::Pound::default(),
        style: syn::AttrStyle::Outer,
        bracket_token: syn::token::Bracket::default(),
        meta: syn::Meta::List(syn::MetaList {
            path: parse_quote!(client),
            delimiter: syn::MacroDelimiter::Paren(syn::token::Paren::default()),
            tokens: args,
        }),
    }
}

/// The marker of an object type: its `ObjectType` impl, the test lane's
/// `<T>Proxy` and, for the native binding, the `<T>Ffi` object that holds it. The exports of the type are the
/// ones of its own `#[client(object, ...)]` impl.
fn object_type(args: TokenStream, item: &ItemStruct) -> syn::Result<TokenStream> {
    api_bones_sdk_model::attrs::is_object_marker(&client_attribute(args))?;
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "a `#[client(object)]` type has no generics",
        ));
    }
    let ty = &item.ident;
    let name = ty.to_string();
    let ffi = uniffi::object_type(ty);
    let proxy = proxy::object(ty);
    Ok(quote! {
        impl ::api_bones_sdk::ObjectType for #ty {
            const NAME: &'static str = #name;
        }
        #ffi
        #proxy
    })
}

fn generate(service: &str, args: TokenStream, item: &Item) -> syn::Result<TokenStream> {
    if let Item::Struct(item) = item {
        return object_type(args, item);
    }
    let client = read(args, item)?;
    let members = members(item);
    argument_counts(&client, &members)?;
    let checks = checks(&client, &members);
    let exports = match item {
        Item::Impl(item) => {
            let home = Home::Impl(&item.self_ty);
            let mut out = wasm::expand(service, &client, &home, &members)?;
            out.extend(uniffi::expand(service, &client, &home, &members)?);
            out.extend(proxy::expand(service, &client, &item.self_ty, &members)?);
            out
        }
        Item::Mod(item) => {
            let home = Home::Module(&item.ident);
            let mut out = wasm::expand(service, &client, &home, &members)?;
            out.extend(uniffi::expand(service, &client, &home, &members)?);
            out
        }
        _ => return Err(syn::Error::new_spanned(item, "`#[client]` goes on an impl")),
    };
    Ok(quote!(#checks #exports))
}

/// Refuses an export with more than [`MOST_ARGUMENTS`] parameters, the
/// receiver counted.
fn argument_counts(client: &Client, members: &[Member]) -> syn::Result<()> {
    for (export, member) in client.exports.iter().zip(members) {
        let receiver = usize::from(export.shape == Shape::Method);
        let count = member.inputs.len() + receiver;
        if count > MOST_ARGUMENTS {
            return Err(syn::Error::new_spanned(
                &member.ident,
                format!(
                    "export `{}` has {count} parameters, receiver included, and the most is {MOST_ARGUMENTS}: take the args message as one parameter",
                    export.method
                ),
            ));
        }
    }
    Ok(())
}

/// The exported items of the impl or module, in source order.
fn members(item: &Item) -> Vec<Member> {
    let marked =
        |attrs: &[syn::Attribute]| api_bones_sdk_model::attrs::find(attrs, "export").is_some();
    match item {
        Item::Impl(item) => Member::of_impl(item),
        Item::Mod(item) => item
            .content
            .iter()
            .flat_map(|(_, items)| items)
            .filter_map(|member| match member {
                Item::Fn(function) if marked(&function.attrs) => Some(Member::of_fn(&function.sig)),
                Item::Const(constant) if marked(&constant.attrs) => {
                    Some(Member::of_const(&constant.ident, &constant.ty))
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The model of this one impl.
///
/// A macro sees one item, so the other types of the crate are unknown to it.
/// Each name the impl mentions is declared as an error type of a stand-in
/// file, which makes the model's own check of the error type pass for names
/// and leaves every other rule to the model. Messages are named by their full
/// path, which the model reads without declarations. That the names really are
/// errors is asserted by [`checks`].
fn read(args: TokenStream, item: &Item) -> syn::Result<Client> {
    let mut marked = item.clone();
    let attrs = match &mut marked {
        Item::Impl(item) => &mut item.attrs,
        Item::Mod(item) => &mut item.attrs,
        _ => return Err(syn::Error::new_spanned(item, "`#[client]` goes on an impl")),
    };
    attrs.push(client_attribute(args));
    let mut names = Vec::new();
    names_in(item.to_token_stream(), &mut names);
    names.sort();
    names.dedup();
    let mut items: Vec<Item> = Vec::new();
    for name in &names {
        if let Ok(stand_in) =
            syn::parse2::<Item>(quote!(#[error(emitter = "stand-in")] enum #name {}))
        {
            items.push(stand_in);
        }
    }
    items.push(marked);
    let file = syn::File {
        shebang: None,
        attrs: Vec::new(),
        items,
    };
    let model = Model::from_files_deferred([&file])?;
    model
        .clients
        .into_iter()
        .next()
        .ok_or_else(|| syn::Error::new_spanned(item, "`#[client]` goes on an impl"))
}

/// Every identifier in `tokens`.
fn names_in(tokens: TokenStream, out: &mut Vec<syn::Ident>) {
    for token in tokens {
        match token {
            TokenTree::Ident(ident) => out.push(ident),
            TokenTree::Group(group) => names_in(group.stream(), out),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

/// The object types an export names: the one it returns and the ones it takes
/// by reference.
fn object_types(client: &Client, functions: &[Member]) -> Vec<syn::Type> {
    let mut found: Vec<syn::Type> = Vec::new();
    let mut add = |ty: syn::Type| {
        let text = ty.to_token_stream().to_string();
        if !found
            .iter()
            .any(|kept| kept.to_token_stream().to_string() == text)
        {
            found.push(ty);
        }
    };
    if client.object
        && let Ok(ty) = syn::parse_str(&client.ty)
    {
        add(ty);
    }
    for (export, function) in client.exports.iter().zip(functions) {
        if let Return::Object { name, error } = &export.ret {
            let written = function.output.as_ref().and_then(|output| {
                if error.is_some() {
                    head(output).1.into_iter().next()
                } else {
                    Some(output.clone())
                }
            });
            if let Some(ty) = written.or_else(|| syn::parse_str(name).ok()) {
                add(ty);
            }
        }
        for ((_, ty), param) in function.inputs.iter().zip(export.input.params()) {
            if param.object
                && let syn::Type::Reference(reference) = ty
            {
                add((*reference.elem).clone());
            }
        }
    }
    found
}

/// A constant that does not compile unless every error converts into the SDK's
/// error and every object type is an `ObjectType`. What crosses is a generated
/// message, a scalar in its wrapper or a handle to an object; the exports' own
/// `decode_strict`, `encode_*` and name guards assert that on wasm32.
fn checks(client: &Client, functions: &[Member]) -> TokenStream {
    let mut error: Vec<syn::Type> = Vec::new();
    for (export, function) in client.exports.iter().zip(functions) {
        let Some(ty) = &function.output else {
            continue;
        };
        if let Return::Result { .. } | Return::Object { error: Some(_), .. } = &export.ret {
            error.extend(head(ty).1.into_iter().nth(1));
        }
    }
    let objects = object_types(client, functions);
    if error.is_empty() && objects.is_empty() {
        return TokenStream::new();
    }
    let errors = (!error.is_empty()).then(|| {
        quote! {
            fn error<E: ::core::convert::Into<::api_bones_sdk::Error>>() {}
            #( error::<#error>(); )*
        }
    });
    let objects = (!objects.is_empty()).then(|| {
        quote! {
            fn object<T: ::api_bones_sdk::ObjectType>() {}
            #( object::<#objects>(); )*
        }
    });
    quote! {
        const _: fn() = || {
            #errors
            #objects
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::flat;

    const IMPL: &str = r"
        impl NumbersClient {
            #[export(sync)]
            pub fn label(&self, n: u32) -> String { body() }
            #[export]
            pub fn list(&self, limit: u32) -> ListCall<generated::contract::sdk::v1::Number> { body() }
            #[export(sync)]
            pub fn reset(&self) { body() }
            #[export]
            pub async fn get(&self, id: String) -> Result<generated::contract::sdk::v1::Number, NumbersError> { body() }
            pub fn plain(&self) {}
            #[export]
            pub async fn clear(&self) -> Result<(), Error> { body() }
        }
    ";

    fn run(args: TokenStream, item: &str) -> TokenStream {
        expand_for(Ok("svc".to_owned()), args, item.parse().expect("tokens"))
    }

    fn sample() -> TokenStream {
        run(
            quote!(surface = "numbers", proto = generated::contract::sdk::v1),
            IMPL,
        )
    }

    #[test]
    fn the_impl_is_kept_without_its_export_attributes() {
        let text = flat(&sample());
        assert!(text.starts_with("implNumbersClient{"), "{text}");
        assert!(
            text.contains(
                "pubfnlist(&self,limit:u32)->ListCall<generated::contract::sdk::v1::Number>{crate::__api_bones_l2_register();body()}"
            ),
            "{text}"
        );
        assert!(text.contains("pubfnplain(&self){}"), "{text}");
        assert!(!text.contains("#[export"), "{text}");
    }

    #[test]
    fn an_export_over_the_argument_limit_is_refused_with_the_item_kept() {
        for (item, count) in [
            (
                "impl C { #[export(sync)] pub fn many(&self, a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32) -> u32 { body() } }",
                8,
            ),
            (
                "mod m { #[export(sync)] pub fn many(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32) -> u32 { body() } }",
                8,
            ),
        ] {
            let text = flat(&run(
                quote!(surface = "s", proto = generated::contract::sdk::v1),
                item,
            ));
            assert!(text.starts_with("::core::compile_error!"), "{text}");
            assert!(
                text.contains(&format!(
                    "export`many`has{count}parameters,receiverincluded,andthemostis7:taketheargsmessageasoneparameter"
                )),
                "{text}"
            );
            assert!(text.contains("pubfnmany("), "{text}");
            assert!(!text.contains("js_name"), "{text}");
        }
    }

    #[test]
    fn an_export_at_the_argument_limit_is_accepted_without_an_attribute() {
        for item in [
            "impl C { #[export(sync)] pub fn most(&self, a: u32, b: u32, c: u32, d: u32, e: u32, f: u32) -> u32 { body() } }",
            "impl C { #[export(sync)] pub fn most(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32) -> u32 { body() } }",
        ] {
            let text = flat(&run(
                quote!(surface = "s", proto = generated::contract::sdk::v1),
                item,
            ));
            assert!(!text.contains("compile_error"), "{text}");
            assert!(text.contains("js_name=\"svc__C__most\""), "{text}");
            assert!(text.contains("implC{pubfnmost("), "{text}");
        }
    }

    #[test]
    fn the_expansion_is_valid_rust() {
        syn::parse2::<syn::File>(sample()).expect("a file");
    }

    #[test]
    fn every_error_must_convert_into_the_sdk_error() {
        let text = flat(&sample());
        assert!(text.contains("error::<NumbersError>();"), "{text}");
        assert!(text.contains("error::<Error>();"), "{text}");
        assert!(
            text.contains("fnerror<E:::core::convert::Into<::api_bones_sdk::Error>>(){}"),
            "{text}"
        );
        assert!(!text.contains("Wire"), "{text}");
    }

    #[test]
    fn an_impl_without_a_result_export_has_no_checks() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export(sync)] fn b(&self) {} #[export] fn l(&self) -> ListCall<generated::contract::v1::Number> { body() } }",
        ));
        assert!(!text.contains("fnerror"), "{text}");
        let text = flat(&run(quote!(surface = "s"), "impl C {}"));
        assert!(!text.contains("fnerror"), "{text}");
    }

    #[test]
    fn the_wasm_exports_are_generated_for_the_resolved_service() {
        let text = flat(&sample());
        assert!(
            text.contains("js_name=\"svc__NumbersClient__list\""),
            "{text}"
        );
        assert!(
            text.contains("js_name=\"svc__NumbersClient__label\""),
            "{text}"
        );
    }

    #[test]
    fn the_surface_is_required() {
        let text = flat(&run(TokenStream::new(), IMPL));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.contains("surface"), "{text}");
        assert!(text.contains("implNumbersClient{"), "{text}");
    }

    #[test]
    fn the_model_refuses_what_it_refuses_with_the_item_kept() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export] fn a(&self) {} }",
        ));
        assert!(text.contains("anasyncexportis`async`"), "{text}");
        assert!(
            text.contains("implC{fna(&self){crate::__api_bones_l2_register();}}"),
            "{text}"
        );
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export] async fn a(&self, n: u8) -> Result<(), Error> { body() } }",
        ));
        assert!(text.contains("nomessagetoarriveas"), "{text}");
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export] async fn a(&mut self) -> Result<(), Error> { body() } }",
        ));
        assert!(text.contains("takes`&self`"), "{text}");
    }

    #[test]
    fn an_async_list_or_batch_export_is_refused_with_the_rule_and_a_stream_stays_async() {
        for handle in ["ListCall", "Batch"] {
            let text = flat(&run(
                quote!(surface = "s"),
                &format!(
                    "impl C {{ #[export] async fn a(&self) -> {handle}<generated::contract::v1::Number> {{ body() }} }}"
                ),
            ));
            assert!(
                text.contains("aListCallorBatchexportisaplain`fn`returningthehandle,not`async`"),
                "{handle}: {text}"
            );
        }
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export] async fn a(&self) -> Stream<generated::contract::v1::Number> { body() } }",
        ));
        assert!(!text.contains("compile_error"), "{text}");
        assert!(text.contains("ApiBonesJsCAHandle"), "{text}");
    }

    #[test]
    fn a_from_host_in_the_impl_is_kept_and_its_options_message_reaches_the_constructor() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { pub fn from_host(base_url: String, host: JsValue, options: generated::contract::v1::COptions) -> Result<Self, Error> { body() } }",
        ));
        assert!(
            text.contains("pubfnfrom_host(base_url:String,host:JsValue,options:generated::contract::v1::COptions)"),
            "{text}"
        );
        assert!(
            text.contains(
                "<C>::from_host(base_url,host,::api_bones_sdk::__private::decode_options(&__options)?)"
            ),
            "{text}"
        );
    }

    #[test]
    fn an_option_of_from_host_that_is_not_a_message_is_refused() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { pub fn from_host(base_url: String, host: JsValue, size: u32) -> Result<Self, Error> { body() } }",
        ));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.contains("option`size`"), "{text}");
        assert!(text.contains("optionsmessage"), "{text}");
    }

    #[test]
    fn more_than_one_option_is_refused() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { pub fn from_host(base_url: String, host: JsValue, a: A, b: B) -> Result<Self, Error> { body() } }",
        ));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.contains("oneoptionsmessage"), "{text}");
    }

    #[test]
    fn a_trait_impl_or_generic_impl_is_refused() {
        let text = flat(&run(quote!(surface = "s"), "impl<T> C<T> {}"));
        assert!(text.contains("inherent,non-genericimpl"), "{text}");
        let text = flat(&run(
            quote!(surface = "s"),
            "impl Drop for C { fn drop(&mut self) {} }",
        ));
        assert!(text.contains("inherent,non-genericimpl"), "{text}");
    }

    #[test]
    fn a_service_that_cannot_be_named_is_reported_with_the_item_kept() {
        let text = flat(&expand_for(
            Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "no service",
            )),
            quote!(surface = "s"),
            quote!(impl C {}),
        ));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.ends_with("implC{}"), "{text}");
    }

    #[test]
    fn an_item_that_is_neither_an_impl_a_module_nor_a_struct_is_only_refused() {
        let text = flat(&run(quote!(surface = "s"), "enum S { A }"));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.contains("impl,aninlinemoduleor"), "{text}");
        assert!(!text.contains("enumS"), "{text}");
    }

    #[test]
    fn a_struct_marked_object_is_an_object_type_with_its_native_object() {
        let text = flat(&run(quote!(object), "pub struct WidgetView { id: u32 }"));
        assert!(text.starts_with("pubstructWidgetView{id:u32}"), "{text}");
        assert!(
            text.contains(
                "impl::api_bones_sdk::ObjectTypeforWidgetView{constNAME:&'staticstr=\"WidgetView\";}"
            ),
            "{text}"
        );
        assert!(
            text.contains("#[derive(::uniffi::Object)]pubstructWidgetViewFfi{"),
            "{text}"
        );
        assert!(
            text.contains("pub(crate)inner:::std::sync::Arc<WidgetView>,"),
            "{text}"
        );
        assert!(
            text.contains("#[cfg(all(feature=\"uniffi\",not(target_arch=\"wasm32\")))]"),
            "{text}"
        );
        assert!(!text.contains("compile_error"), "{text}");
        syn::parse2::<syn::File>(run(quote!(object), "pub struct WidgetView;")).expect("a file");
    }

    #[test]
    fn an_object_struct_takes_no_other_argument_no_generics_and_the_item_is_kept() {
        for (args, item, message) in [
            (
                quote!(),
                "struct W;",
                "`#[client]`onatypeis`#[client(object)]`",
            ),
            (
                quote!(object, surface = "s"),
                "struct W;",
                "takesnootherargument",
            ),
            (quote!(surface = "s"), "struct W;", "takesnootherargument"),
            (quote!(from_host), "struct W;", "takesnootherargument"),
            (quote!(object), "struct W<T>(T);", "hasnogenerics"),
        ] {
            let text = flat(&run(args, item));
            assert!(text.starts_with("::core::compile_error!"), "{text}");
            assert!(text.contains(message), "{item}: {text}");
            assert!(text.contains("structW"), "{item}: {text}");
            assert!(!text.contains("ObjectType"), "{item}: {text}");
        }
    }

    const CLIENT_OF_OBJECTS: &str = r"
        impl WidgetsClient {
            #[export]
            pub async fn open_view(&self, id: String) -> Result<WidgetView, Error> { body() }
            #[export]
            pub async fn reopen(&self, id: String) -> Result<WidgetView, NumbersError> { body() }
            #[export(sync)]
            pub fn same_widget(&self, a: &WidgetView, b: &WidgetView) -> bool { body() }
            #[export(sync)]
            pub fn first_label(&self, view: &WidgetView) -> Label { body() }
            #[export(sync)]
            pub fn live_views(&self) -> u32 { body() }
        }
    ";

    #[test]
    fn every_object_an_export_returns_or_takes_must_be_an_object_type_once() {
        let text = flat(&run(
            quote!(surface = "s", proto = generated::contract::v1),
            CLIENT_OF_OBJECTS,
        ));
        assert!(!text.starts_with("::core::compile_error!"), "{text}");
        // A test lane carries `Error` alone: the refusal of `reopen` is gated to
        // that lane, and it is the only refusal.
        assert_eq!(text.matches("compile_error").count(), 1, "{text}");
        assert!(
            text.contains("#[cfg(all(feature=\"testkit\",feature=\"uniffi\",not(target_arch=\"wasm32\")))]::core::compile_error!(\"`WidgetsClient::reopen`"),
            "{text}"
        );
        assert!(
            text.contains("fnobject<T:::api_bones_sdk::ObjectType>(){}"),
            "{text}"
        );
        for object in ["WidgetView", "Label"] {
            let assertion = format!("object::<{object}>();");
            assert_eq!(text.matches(&assertion).count(), 1, "{object}: {text}");
        }
        assert!(!text.contains("object::<&"), "{text}");
        assert!(!text.contains("object::<u32>"), "{text}");
        // The error of an export that returns an object is checked like any.
        assert!(text.contains("error::<Error>();"), "{text}");
        assert!(text.contains("error::<NumbersError>();"), "{text}");
        syn::parse2::<syn::File>(run(
            quote!(surface = "s", proto = generated::contract::v1),
            CLIENT_OF_OBJECTS,
        ))
        .expect("a file");
    }

    #[test]
    fn the_impl_of_an_object_asserts_its_own_type_and_has_no_constructor() {
        let text = flat(&run(
            quote!(object, surface = "s"),
            r"impl WidgetView {
                #[export(sync)] pub fn name(&self) -> String { body() }
                #[export] pub async fn reload(&self) -> Result<WidgetView, Error> { body() }
            }",
        ));
        assert!(!text.contains("compile_error"), "{text}");
        // The impl asserts its own type once; the free export of its class
        // asserts the impl type and the client type, the same type here.
        let (kept, exports) = text.split_once("js_name=").expect("a wasm class");
        assert_eq!(kept.matches("object::<WidgetView>();").count(), 1, "{text}");
        assert_eq!(
            exports.matches("object::<WidgetView>();").count(),
            2,
            "{text}"
        );
        assert!(text.contains("js_name=\"svc__WidgetView__name\""), "{text}");
        assert!(
            text.contains("js_name=\"svc__WidgetView__reload\""),
            "{text}"
        );
        assert!(text.contains("js_name=\"__api_bones_sdk_free\""), "{text}");
        for absent in ["__new", "from_host", "uniffi::constructor"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
        assert!(text.contains("implWidgetViewProxy{"), "{text}");
        assert!(!text.contains("pubstructWidgetViewFfi"), "{text}");
        assert!(text.contains("pubfnsvc_widgetview_name("), "{text}");
        assert!(text.contains("pubasyncfnsvc_widgetview_reload("), "{text}");
    }

    #[test]
    fn an_object_impl_with_a_from_host_or_a_handle_export_is_refused_with_the_item_kept() {
        let text = flat(&run(
            quote!(object, surface = "s"),
            "impl W { pub fn from_host(base_url: String, host: JsValue) -> Result<Self, Error> { body() } }",
        ));
        assert!(text.starts_with("::core::compile_error!"), "{text}");
        assert!(text.contains("hasno`from_host`"), "{text}");
        assert!(text.contains("implW{"), "{text}");
        let text = flat(&run(
            quote!(object, surface = "s"),
            "impl W { #[export] fn l(&self) -> ListCall<generated::contract::v1::Number> { body() } }",
        ));
        assert!(text.contains("anobjectexportsnohandle"), "{text}");
    }

    #[test]
    fn a_double_underscore_in_a_name_is_refused() {
        let text = flat(&run(
            quote!(surface = "s"),
            "impl C { #[export(sync)] fn a__b(&self) {} }",
        ));
        assert!(text.contains("`__`"), "{text}");
    }

    #[test]
    fn the_real_entry_point_resolves_the_service_from_the_build() {
        let text = flat(&expand(quote!(surface = "s"), quote!(impl C {})));
        assert!(
            text.contains("js_name=\"") && text.contains("__C__new\""),
            "{text}"
        );
    }

    const STATICS: &str = r"
        impl Tools {
            #[export(sync)]
            pub fn label(value: u32) -> String { body() }
            #[export(sync)]
            pub const LIMIT: u32 = 5;
            #[export(sync)]
            pub fn check(&self) -> Result<(), Error> { body() }
        }
    ";

    #[test]
    fn a_static_function_and_a_constant_are_static_exports_of_the_class() {
        let text = flat(&run(
            quote!(surface = "s", proto = generated::contract::v1),
            STATICS,
        ));
        assert!(!text.contains("#[export"), "{text}");
        assert!(
            text.contains("pubfnlabel(value:u32)->String{crate::__api_bones_l2_register();body()}"),
            "{text}"
        );
        assert!(text.contains("pubconstLIMIT:u32=5;"), "{text}");
        assert!(text.contains("js_name=\"svc__Tools__label\""), "{text}");
        assert!(text.contains("js_name=\"svc__Tools__LIMIT\""), "{text}");
        assert!(text.contains("pubfnlabel_js(__args:"), "{text}");
        assert!(text.contains("pubfnlimit_const_js(__args:"), "{text}");
        assert!(text.contains("<Tools>::label(value)"), "{text}");
        assert!(text.contains("<Tools>::LIMIT"), "{text}");
        assert!(text.contains("__client.check()"), "{text}");
    }

    #[test]
    fn a_client_module_is_kept_and_expands_to_a_class_without_an_instance() {
        let text = flat(&run(
            quote!(surface = "s", proto = generated::contract::v1),
            "mod digits { #[export(sync)] pub fn doubled(value: u32) -> u32 { body() } #[export(sync)] pub const BASE: u32 = 10; }",
        ));
        assert!(text.contains("moddigits{"), "{text}");
        assert!(
            text.contains("pubfndoubled(value:u32)->u32{crate::__api_bones_l2_register();body()}"),
            "{text}"
        );
        assert!(!text.contains("#[export"), "{text}");
        assert!(text.contains("js_name=\"svc__digits__doubled\""), "{text}");
        assert!(text.contains("self::digits::doubled(value)"), "{text}");
        assert!(text.contains("self::digits::BASE"), "{text}");
        assert!(text.contains("pubstructApiBonesJsdigits{}"), "{text}");
        assert!(!text.contains("__new"), "{text}");
        assert!(!text.contains("from_host"), "{text}");
        assert!(!text.contains("inner"), "{text}");
        syn::parse2::<syn::File>(run(
            quote!(surface = "s", proto = generated::contract::v1),
            "mod digits { #[export(sync)] pub fn doubled(value: u32) -> u32 { body() } }",
        ))
        .expect("a file");
    }

    #[test]
    fn a_module_that_breaks_a_rule_is_reported_with_the_module_kept() {
        let text = flat(&run(
            quote!(surface = "s"),
            "mod m { #[export] pub async fn f() -> Result<(), Error> { body() } }",
        ));
        assert!(text.contains("anasyncexporttakes`&self`"), "{text}");
        assert!(text.contains("modm{"), "{text}");
    }
}

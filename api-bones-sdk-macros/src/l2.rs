// SPDX-License-Identifier: MIT
//! `l2!`: names a Layer 2 crate's service error catalogs once and generates
//! what registers and renders them.
//!
//! `l2! { error_catalogs = <expr> }` goes once at the crate root; `<expr>` is a
//! `&[(&str, &str, &str)]` of `(emitter, locale, json)` rows, `&[]` when the
//! crate has none. It expands to:
//!
//! - `crate::__api_bones_l2_register()`, `Once`-guarded, which registers every
//!   row. Every `#[export]` calls it as its first statement, so registration has
//!   run before a refusal renders, on wasm32 and in a cdylib alike. No
//!   `inventory` is involved.
//! - the `UniFFI` export `format_error` of the crate's own namespace (native
//!   builds with the `uniffi` feature);
//! - the wasm exports (wasm32 builds with the `wasm` feature): `resolve_error`,
//!   which negotiates the locale and walks the key chain in Rust;
//!   `negotiate_locale` and `register_catalog`, which the generated lazy
//!   loader calls; and the hidden `__api_bones_load_bones_catalog`, which
//!   admits a non-`en` `bones` chunk only when its digest is the compiled one.

use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{Expr, Ident, Token};

use crate::common::private;

/// The parsed `error_catalogs = <expr>`.
struct Input {
    catalogs: Expr,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let key: Ident = input.parse()?;
        if key != "error_catalogs" {
            return Err(syn::Error::new(
                key.span(),
                "`l2!` takes `error_catalogs = <table>`; write `error_catalogs = &[]` when the crate has none",
            ));
        }
        input.parse::<Token![=]>()?;
        let catalogs: Expr = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self { catalogs })
    }
}

pub(crate) fn expand(input: TokenStream) -> TokenStream {
    match syn::parse2::<Input>(input) {
        Ok(Input { catalogs }) => generate(&catalogs),
        Err(error) => error.to_compile_error(),
    }
}

fn generate(catalogs: &Expr) -> TokenStream {
    let private = private();
    quote! {
        #[doc(hidden)]
        pub fn __api_bones_l2_register() {
            static REGISTERED: ::std::sync::Once = ::std::sync::Once::new();
            REGISTERED.call_once(|| {
                let table: &[(&str, &str, &str)] = #catalogs;
                for (emitter, locale, json) in table {
                    #private::register_catalog(emitter, locale, json);
                }
            });
        }

        /// The message of a failed call for a person: `error` holds the
        /// `bones.sdk.v1.CallError` bytes, the answer the
        /// `bones.sdk.v1.FormatResult` bytes.
        #[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
        #[::uniffi::export]
        #[must_use]
        pub fn format_error(
            error: ::std::vec::Vec<u8>,
            locale: ::std::string::String,
            time_zone: ::core::option::Option<::std::string::String>,
        ) -> ::std::vec::Vec<u8> {
            crate::__api_bones_l2_register();
            ::api_bones_sdk_ffi::format::format_error_bytes(error, &locale, time_zone)
        }

        /// The patterns of a refusal, or of one of its violations (`error`
        /// then names its `rule`), in the negotiated locale; the host formats
        /// them. Refuses with `locale_not_loaded` when the locale's chunk is not
        /// registered.
        #[cfg(all(feature = "wasm", target_arch = "wasm32"))]
        const _: () = {
            use #private::wasm_bindgen;

            #[wasm_bindgen::prelude::wasm_bindgen(js_name = "resolve_error")]
            pub fn resolve_error(
                error: wasm_bindgen::JsValue,
                locale: ::std::string::String,
            ) -> ::core::result::Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
                crate::__api_bones_l2_register();
                let text = |name: &str| -> ::core::option::Option<::std::string::String> {
                    #private::js_sys::Reflect::get(&error, &wasm_bindgen::JsValue::from_str(name))
                        .ok()
                        .and_then(|value| value.as_string())
                };
                let read = |name: &str| text(name).unwrap_or_default();
                let identity = match text("rule") {
                    ::core::option::Option::Some(rule) => #private::ErrorIdentity::violation(
                        ::core::option::Option::Some(rule.as_str()),
                        Ok(::core::default::Default::default()),
                    ),
                    ::core::option::Option::None => #private::ErrorIdentity::error(
                        &read("platform"),
                        Some(read("code").as_str()),
                        Some(read("emitter").as_str()),
                        Ok(::core::default::Default::default()),
                    ),
                };
                let resolved = #private::resolve(&identity, &locale).map_err(|_| {
                    wasm_bindgen::JsValue::from_str("locale_not_loaded")
                })?;
                let out = #private::js_sys::Object::new();
                let set = |name: &str, value: wasm_bindgen::JsValue| {
                    let _ = #private::js_sys::Reflect::set(
                        &out,
                        &wasm_bindgen::JsValue::from_str(name),
                        &value,
                    );
                };
                set("tag", wasm_bindgen::JsValue::from_str(resolved.tag));
                set("formatTag", wasm_bindgen::JsValue::from_str(resolved.format_tag));
                set("pluralTag", wasm_bindgen::JsValue::from_str(resolved.plural_tag));
                set("titlePattern", wasm_bindgen::JsValue::from_str(&resolved.title));
                if let Some(hint) = &resolved.hint {
                    set("hintPattern", wasm_bindgen::JsValue::from_str(hint));
                }
                set(
                    "args",
                    #private::js_sys::Reflect::get(&error, &wasm_bindgen::JsValue::from_str("args"))
                        .unwrap_or(wasm_bindgen::JsValue::UNDEFINED),
                );
                Ok(out.into())
            }

            /// The platform locale a viewer's tag negotiates to.
            #[wasm_bindgen::prelude::wasm_bindgen(js_name = "negotiate_locale")]
            pub fn negotiate_locale(requested: ::std::string::String) -> ::std::string::String {
                #private::negotiate_locale(&requested).to_owned()
            }

            /// Registers one service emitter's catalog chunk; the store keeps
            /// which locales are loaded.
            #[wasm_bindgen::prelude::wasm_bindgen(js_name = "register_catalog")]
            pub fn register_catalog(
                emitter: ::std::string::String,
                locale: ::std::string::String,
                json: ::std::string::String,
            ) {
                crate::__api_bones_l2_register();
                #private::register_catalog(&emitter, &locale, &json);
            }

            /// Admits a non-`en` `bones` chunk when its digest is the one
            /// compiled into this module; refuses with `catalog_digest`.
            #[doc(hidden)]
            #[wasm_bindgen::prelude::wasm_bindgen(js_name = "__api_bones_load_bones_catalog")]
            pub fn __api_bones_load_bones_catalog(
                locale: ::std::string::String,
                json: ::std::string::String,
            ) -> ::core::result::Result<(), wasm_bindgen::JsValue> {
                #private::load_bones_catalog(&locale, &json)
                    .map_err(|_| wasm_bindgen::JsValue::from_str("catalog_digest"))
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(tokens: &TokenStream) -> String {
        tokens.to_string().split_whitespace().collect()
    }

    #[test]
    fn registration_is_once_guarded_and_walks_the_table() {
        let text = flat(&expand(quote!(error_catalogs = crate::ERROR_CATALOGS)));
        assert!(text.contains("pubfn__api_bones_l2_register()"), "{text}");
        assert!(text.contains("::std::sync::Once::new()"), "{text}");
        assert!(text.contains("crate::ERROR_CATALOGS"), "{text}");
        assert!(
            text.contains("register_catalog(emitter,locale,json)"),
            "{text}"
        );
    }

    #[test]
    fn both_formatter_exports_register_first() {
        let text = flat(&expand(quote!(error_catalogs = &[])));
        let uniffi = text.find("pubfnformat_error(").expect("uniffi export");
        assert!(text[uniffi..].contains(
            "crate::__api_bones_l2_register();::api_bones_sdk_ffi::format::format_error_bytes"
        ));
        let wasm = text.find("pubfnresolve_error(").expect("wasm export");
        assert!(text[wasm..].contains("ErrorIdentity::violation("), "{text}");
        assert!(text[wasm..].contains("crate::__api_bones_l2_register();"));
        assert!(text.contains("\"locale_not_loaded\""), "{text}");
    }

    #[test]
    fn the_loader_exports_are_generated() {
        let text = flat(&expand(quote!(error_catalogs = &[])));
        assert!(text.contains("js_name=\"negotiate_locale\""), "{text}");
        assert!(text.contains("js_name=\"register_catalog\""), "{text}");
        let load = text
            .find("pubfn__api_bones_load_bones_catalog(")
            .expect("export");
        assert!(
            text[load..].contains("load_bones_catalog(&locale,&json)"),
            "{text}"
        );
        assert!(text.contains("\"catalog_digest\""), "{text}");
    }

    #[test]
    fn another_key_is_refused() {
        let text = flat(&expand(quote!(catalogs = &[])));
        assert!(text.contains("compile_error"), "{text}");
        assert!(text.contains("error_catalogs=<table>"), "{text}");
    }

    #[test]
    fn a_trailing_comma_is_accepted() {
        assert!(!flat(&expand(quote!(error_catalogs = &[],))).contains("compile_error"));
    }
}

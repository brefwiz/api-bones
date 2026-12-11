// SPDX-License-Identifier: MIT
//! The arguments of the SDK attributes, read from the attribute's tokens.
//!
//! A macro receives the arguments as a token stream; the generator finds the
//! same attributes on parsed source and reads the tokens of the attribute. Both
//! reach the same `parse` here, so an attribute means one thing.

use proc_macro2::TokenStream;
use syn::meta::ParseNestedMeta;
use syn::parse::Parser;
use syn::{Attribute, LitStr, Meta};

use crate::ty::path_text;

/// The arguments of `#[client(surface = "...", proto = <module path>)]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientArgs {
    /// The `sdk_surfaces` id every export of the impl belongs to.
    pub surface: String,
    /// The Rust module that holds the generated `<Method>Args` messages of the
    /// impl's exports, such as `generated::contract::sdk::v1`. Each export
    /// without `args = ...` takes `<proto>::<PascalMethod>Args`. Not needed
    /// when every export takes no parameter or names its `args`.
    pub proto: Option<String>,
    /// The impl is of a `#[client(object)]` type: its class has no constructor
    /// and wraps an object a client export made. Written as a bare `object`.
    pub object: bool,
    /// The trait is a `#[client(host)]` interface its host implements. Written
    /// as a bare `host`; it has no surface, so [`ClientArgs::surface`] is
    /// empty.
    pub host: bool,
    /// `ffi = false`, only beside `object`: no export of the impl has a native
    /// binding.
    pub ffi_off: bool,
    /// [`Sharing::Shared`] when the client is marked `shared`, only on an
    /// instance client: other clients of the crate may be opened over this one
    /// through an `#[export(sync, constructor)]`, and its wrapper shares its
    /// connection and state.
    pub sharing: Sharing,
    /// Where the TypeScript package holds the functions of a client module.
    pub placement: Placement,
}

/// Whether other clients of the crate may be opened over a client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sharing {
    /// No client is opened over it.
    #[default]
    Private,
    /// Written as a bare `shared`.
    Shared,
}

/// What an `#[export]` function is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportForm {
    /// A method of the client's surface.
    #[default]
    Method,
    /// Written as a bare `constructor`: `pub fn <name>(arg: &A) -> Self`, a
    /// client opened over another `shared` client of the crate. Always `sync`
    /// and `ffi = false`.
    Constructor,
}

/// Where the TypeScript package holds the functions of a client module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Top-level exports of the package.
    TopLevel,
    /// Members of the entry's result. Written as a bare `root`.
    Entry,
}

/// Which packages an export is part of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportAudience {
    /// Every published package.
    #[default]
    Published,
    /// `test_only`: the export is gated by a Cargo feature and is no part of a
    /// published package.
    TestOnly,
}

/// The arguments of `#[export]`, `#[export(sync)]`, `#[export(local)]`,
/// `#[export(surface = "...")]` and `#[export(args = <message path>)]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportArgs {
    /// The export is synchronous: no endpoint, no handle.
    pub sync: bool,
    /// An async export that sends no request: it serves no endpoint.
    pub local: bool,
    /// Overrides the surface of the `#[client]` impl for this method.
    pub surface: Option<String>,
    /// The generated message the export's parameters arrive as, when it is not
    /// the `<PascalMethod>Args` of the impl's `proto` module: the request
    /// message of the RPC when the parameters equal it.
    pub args: Option<String>,
    /// `ffi = false`: the export has no native binding.
    pub ffi_off: bool,
    /// [`ExportForm::Constructor`] when the export is marked `constructor`.
    pub form: ExportForm,
    /// `opens = <crate ident>`: the peer SDK crate whose entry the export
    /// opens on the credential object it answers.
    pub opens: Option<String>,
    /// `bin = "..."`: the npm bin the TypeScript package runs the export as.
    pub bin: Option<String>,
    /// `js_name = "..."`: the TypeScript name of the export, in place of the
    /// camel case of the Rust name.
    pub js_name: Option<String>,
    /// [`ExportAudience::TestOnly`] when the export is marked `test_only`.
    pub audience: ExportAudience,
}

/// The arguments of `#[error(emitter = "...")]` on an error type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorArgs {
    /// The `emitter` field of the error JSON.
    pub emitter: String,
}

/// The arguments of `#[error(code = "...", platform = "...")]` on a variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorVariantArgs {
    /// The `code` field of the error JSON.
    pub code: String,
    /// The `platform` field of the error JSON, an `ErrorCode` name.
    pub platform: String,
}

/// The attribute of the given name, spelled bare or behind a path such as
/// `api_bones_sdk::client`.
#[must_use]
pub fn find<'a>(attrs: &'a [Attribute], name: &str) -> Option<&'a Attribute> {
    attrs.iter().find(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name)
    })
}

/// The argument tokens of an attribute: empty for a bare path.
///
/// # Errors
///
/// A [`syn::Error`] when the attribute is written `#[name = value]`.
pub fn tokens(attr: &Attribute) -> syn::Result<TokenStream> {
    match &attr.meta {
        Meta::Path(_) => Ok(TokenStream::new()),
        Meta::List(list) => Ok(list.tokens.clone()),
        Meta::NameValue(_) => Err(syn::Error::new_spanned(
            attr,
            "write the arguments in parentheses, not after `=`",
        )),
    }
}

/// Stores the path value of `meta` into `slot`, refusing a repeat.
fn path_arg(meta: &ParseNestedMeta<'_>, slot: &mut Option<String>) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error("this argument is given twice"));
    }
    *slot = Some(path_text(&meta.value()?.parse::<syn::Path>()?)?);
    Ok(())
}

/// Stores the string value of `meta` into `slot`, refusing a repeat.
fn string_arg(meta: &ParseNestedMeta<'_>, slot: &mut Option<String>) -> syn::Result<()> {
    if slot.is_some() {
        return Err(meta.error("this argument is given twice"));
    }
    *slot = Some(meta.value()?.parse::<LitStr>()?.value());
    Ok(())
}

/// Reads `ffi = false` into `off`, refusing a repeat and any other value.
fn ffi_arg(meta: &ParseNestedMeta<'_>, off: &mut bool) -> syn::Result<()> {
    if *off {
        return Err(meta.error("this argument is given twice"));
    }
    let value = meta.value()?.parse::<syn::LitBool>()?;
    if value.value {
        return Err(syn::Error::new_spanned(
            value,
            "write `ffi = false` or nothing: the native binding is the default",
        ));
    }
    *off = true;
    Ok(())
}

fn require(slot: Option<String>, attr: &str, arg: &str) -> syn::Result<String> {
    slot.ok_or_else(|| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("`#[{attr}]` needs `{arg} = \"...\"`"),
        )
    })
}

/// What the marker of a stateful object type says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObjectMarker {
    /// The type is a stateful object.
    pub object: bool,
    /// The object answers credential asks: its type is a `CredentialSource`,
    /// and a host may hand it to a session as the credential.
    pub credential: bool,
    /// `ffi = false`: the type has no native binding object.
    pub ffi_off: bool,
}

/// Reads `#[client(object)]`, with `credential` and `ffi = false` optional:
/// the marker of a stateful object type.
///
/// # Errors
///
/// A [`syn::Error`] for a missing `object`, a repeated argument or any other
/// argument.
pub fn is_object_marker(attr: &Attribute) -> syn::Result<ObjectMarker> {
    let args = tokens(attr)?;
    let refusal = "`#[client]` on a type is `#[client(object)]` or `#[client(object, credential)]`";
    if args.is_empty() {
        return Err(syn::Error::new_spanned(attr, refusal));
    }
    let mut marker = ObjectMarker::default();
    syn::meta::parser(|meta| {
        if meta.path.is_ident("ffi") {
            return ffi_arg(&meta, &mut marker.ffi_off);
        }
        let slot = if meta.path.is_ident("object") {
            &mut marker.object
        } else if meta.path.is_ident("credential") {
            &mut marker.credential
        } else {
            return Err(meta.error(
                "a `#[client(object)]` type takes no other argument than `credential` and \
                 `ffi = false`",
            ));
        };
        if *slot {
            return Err(meta.error("this argument is given twice"));
        }
        *slot = true;
        Ok(())
    })
    .parse2(args)?;
    if !marker.object {
        return Err(syn::Error::new_spanned(attr, refusal));
    }
    Ok(marker)
}

/// Reads `#[client(host, proto = <module path>)]`, the marker of a trait the
/// host implements.
///
/// # Errors
///
/// A [`syn::Error`] for any other form of `#[client]` on a trait.
pub fn is_host_marker(attr: &Attribute) -> syn::Result<ClientArgs> {
    let args = ClientArgs::parse(tokens(attr)?)?;
    if !args.host {
        return Err(syn::Error::new_spanned(
            attr,
            "`#[client]` on a trait is `#[client(host)]` or `#[client(host, proto = <module path>)]`",
        ));
    }
    Ok(args)
}

impl ClientArgs {
    /// Reads `surface = "..."`, `proto = <module path>`, one of `object` or
    /// `host` and, beside `object`, `ffi = false`.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for an unknown, repeated or missing argument, or
    /// `ffi = false` without `object`.
    pub fn parse(args: TokenStream) -> syn::Result<Self> {
        let mut surface = None;
        let mut proto = None;
        let mut ffi_off = false;
        let span = args.clone();
        let mut object = false;
        let mut host = false;
        let mut root = false;
        let mut shared = false;
        syn::meta::parser(|meta| {
            if meta.path.is_ident("shared") {
                if shared {
                    return Err(meta.error("this argument is given twice"));
                }
                shared = true;
                Ok(())
            } else if meta.path.is_ident("root") {
                if root {
                    return Err(meta.error("this argument is given twice"));
                }
                root = true;
                Ok(())
            } else if meta.path.is_ident("host") {
                if host {
                    return Err(meta.error("this argument is given twice"));
                }
                host = true;
                Ok(())
            } else if meta.path.is_ident("object") {
                if object {
                    return Err(meta.error("this argument is given twice"));
                }
                object = true;
                Ok(())
            } else if meta.path.is_ident("surface") {
                string_arg(&meta, &mut surface)
            } else if meta.path.is_ident("proto") {
                path_arg(&meta, &mut proto)
            } else if meta.path.is_ident("ffi") {
                ffi_arg(&meta, &mut ffi_off)
            } else {
                Err(meta.error(
                    "unknown argument, expected `surface = \"...\"`, `proto = <module path>`, `object`, `host`, `shared` or `ffi = false`",
                ))
            }
        })
        .parse2(args)?;
        if ffi_off && !object {
            return Err(syn::Error::new_spanned(
                span,
                "`ffi = false` goes on `#[client(object, ...)]` or on an `#[export]`",
            ));
        }
        if shared && (object || host || root) {
            return Err(syn::Error::new_spanned(
                span,
                "`shared` goes on an instance `#[client(surface = \"...\", shared)]`, not on an \
                 object, a host interface or a root",
            ));
        }
        let surface = match (host, surface) {
            (false, surface) => require(surface, "client", "surface")?,
            (true, None) if !object => String::new(),
            (true, _) => {
                return Err(syn::Error::new(
                    proc_macro2::Span::call_site(),
                    "`#[client(host)]` takes only `proto = <module path>`: a host interface has no \
                     surface and is no object",
                ));
            }
        };
        Ok(Self {
            surface,
            proto,
            object,
            host,
            ffi_off,
            sharing: if shared {
                Sharing::Shared
            } else {
                Sharing::Private
            },
            placement: if root {
                Placement::Entry
            } else {
                Placement::TopLevel
            },
        })
    }
}

impl ExportArgs {
    /// Reads `sync`, `local`, `test_only`, `constructor`, `surface = "..."`,
    /// `args = <message path>` and `ffi = false`, all optional.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for an unknown or repeated argument, or `local`
    /// beside `sync`.
    pub fn parse(args: TokenStream) -> syn::Result<Self> {
        let mut parsed = Self::default();
        let mut surface = None;
        let mut args_path = None;
        let mut opens = None;
        let mut bin = None;
        let mut js_name = None;
        let span = args.clone();
        syn::meta::parser(|meta| {
            if meta.path.is_ident("constructor") {
                if parsed.form == ExportForm::Constructor {
                    return Err(meta.error("this argument is given twice"));
                }
                parsed.form = ExportForm::Constructor;
                Ok(())
            } else if meta.path.is_ident("sync") {
                if parsed.sync {
                    return Err(meta.error("this argument is given twice"));
                }
                parsed.sync = true;
                Ok(())
            } else if meta.path.is_ident("local") {
                if parsed.local {
                    return Err(meta.error("this argument is given twice"));
                }
                parsed.local = true;
                Ok(())
            } else if meta.path.is_ident("test_only") {
                if parsed.audience == ExportAudience::TestOnly {
                    return Err(meta.error("this argument is given twice"));
                }
                parsed.audience = ExportAudience::TestOnly;
                Ok(())
            } else if meta.path.is_ident("surface") {
                string_arg(&meta, &mut surface)
            } else if meta.path.is_ident("args") {
                path_arg(&meta, &mut args_path)
            } else if meta.path.is_ident("ffi") {
                ffi_arg(&meta, &mut parsed.ffi_off)
            } else if meta.path.is_ident("opens") {
                path_arg(&meta, &mut opens)
            } else if meta.path.is_ident("bin") {
                string_arg(&meta, &mut bin)
            } else if meta.path.is_ident("js_name") {
                string_arg(&meta, &mut js_name)
            } else {
                Err(meta.error(
                    "unknown argument, expected `sync`, `local`, `test_only`, `surface = \"...\"`, `args = <message path>`, `opens = <crate>`, `bin = \"...\"`, `js_name = \"...\"`, `constructor` or `ffi = false`",
                ))
            }
        })
        .parse2(args)?;
        if parsed.sync && parsed.local {
            return Err(syn::Error::new_spanned(
                span,
                "`local` marks an async export: a `sync` export already sends nothing",
            ));
        }
        if parsed.form == ExportForm::Constructor {
            if !parsed.sync || !parsed.ffi_off {
                return Err(syn::Error::new_spanned(
                    span,
                    "a `constructor` export is `#[export(sync, constructor, ffi = false)]`: it is \
                     synchronous and has no native binding",
                ));
            }
            if parsed.audience == ExportAudience::TestOnly
                || args_path.is_some()
                || opens.is_some()
                || bin.is_some()
                || js_name.is_some()
            {
                return Err(syn::Error::new_spanned(
                    span,
                    "a `constructor` export takes only `sync`, `ffi = false` and `surface = \"...\"`",
                ));
            }
        }
        if let Some(name) = &js_name {
            let camel = name.starts_with(|c: char| c.is_ascii_lowercase())
                && name.chars().all(|c| c.is_ascii_alphanumeric());
            if !camel {
                return Err(syn::Error::new_spanned(
                    span,
                    "a `js_name` matches `^[a-z][A-Za-z0-9]*$`",
                ));
            }
        }
        parsed.js_name = js_name;
        parsed.surface = surface;
        parsed.args = args_path;
        parsed.opens = opens;
        parsed.bin = bin;
        Ok(parsed)
    }
}

impl ErrorArgs {
    /// Reads `emitter = "..."`.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for an unknown, repeated or missing argument.
    pub fn parse(args: TokenStream) -> syn::Result<Self> {
        let mut emitter = None;
        syn::meta::parser(|meta| {
            if meta.path.is_ident("emitter") {
                string_arg(&meta, &mut emitter)
            } else {
                Err(meta.error("unknown argument, expected `emitter = \"...\"`"))
            }
        })
        .parse2(args)?;
        Ok(Self {
            emitter: require(emitter, "error", "emitter")?,
        })
    }
}

impl ErrorVariantArgs {
    /// Reads `code = "..."` and `platform = "..."`.
    ///
    /// # Errors
    ///
    /// A [`syn::Error`] for an unknown, repeated or missing argument.
    pub fn parse(args: TokenStream) -> syn::Result<Self> {
        let mut code = None;
        let mut platform = None;
        syn::meta::parser(|meta| {
            if meta.path.is_ident("code") {
                string_arg(&meta, &mut code)
            } else if meta.path.is_ident("platform") {
                string_arg(&meta, &mut platform)
            } else {
                Err(meta
                    .error("unknown argument, expected `code = \"...\"` or `platform = \"...\"`"))
            }
        })
        .parse2(args)?;
        Ok(Self {
            code: require(code, "error", "code")?,
            platform: require(platform, "error", "platform")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(text: &str) -> TokenStream {
        text.parse().expect("tokens")
    }

    fn attr(text: &str) -> Attribute {
        let item: syn::ItemFn = syn::parse_str(&format!("{text} fn f() {{}}")).expect("an item");
        item.attrs.into_iter().next().expect("an attribute")
    }

    #[test]
    fn export_reads_a_camel_case_js_name_once() {
        let parsed = ExportArgs::parse(stream("sync, js_name = \"default\"")).expect("ok");
        assert_eq!(parsed.js_name.as_deref(), Some("default"));
        for refused in ["", "Default", "a-b", "a_b", "9a"] {
            let error =
                ExportArgs::parse(stream(&format!("js_name = \"{refused}\""))).expect_err(refused);
            assert!(error.to_string().contains("a `js_name` matches"), "{error}");
        }
        let twice =
            ExportArgs::parse(stream("js_name = \"a\", js_name = \"b\"")).expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
    }

    #[test]
    fn client_reads_its_surface() {
        let parsed = ClientArgs::parse(stream("surface = \"connect-pagination\"")).expect("ok");
        assert_eq!(parsed.surface, "connect-pagination");
    }

    #[test]
    fn client_refuses_missing_unknown_and_repeated_arguments() {
        let missing = ClientArgs::parse(stream("")).expect_err("missing");
        assert!(missing.to_string().contains("needs `surface"), "{missing}");
        let unknown = ClientArgs::parse(stream("surfaces = \"x\"")).expect_err("unknown");
        assert!(
            unknown.to_string().contains("unknown argument"),
            "{unknown}"
        );
        let twice =
            ClientArgs::parse(stream("surface = \"a\", surface = \"b\"")).expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
        let not_a_string = ClientArgs::parse(stream("surface = 3")).expect_err("literal");
        assert_ne!(not_a_string.to_string(), "");
    }

    #[test]
    fn client_reads_shared_once_and_only_on_an_instance_client() {
        let parsed = ClientArgs::parse(stream("surface = \"s\", shared")).expect("shared");
        assert_eq!(parsed.sharing, Sharing::Shared);
        assert_eq!(
            ClientArgs::parse(stream("surface = \"s\""))
                .expect("plain")
                .sharing,
            Sharing::Private
        );
        let twice =
            ClientArgs::parse(stream("surface = \"s\", shared, shared")).expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
        for refused in [
            "surface = \"s\", object, shared",
            "host, shared",
            "surface = \"s\", root, shared",
        ] {
            let error = ClientArgs::parse(stream(refused)).expect_err(refused);
            assert!(
                error.to_string().contains("instance `#[client"),
                "{refused}: {error}"
            );
        }
    }

    #[test]
    fn export_reads_a_constructor_only_beside_sync_and_ffi_off() {
        let parsed = ExportArgs::parse(stream("sync, constructor, ffi = false, surface = \"s\""))
            .expect("ok");
        assert!(parsed.form == ExportForm::Constructor && parsed.sync && parsed.ffi_off);
        assert_eq!(parsed.surface.as_deref(), Some("s"));
        assert_eq!(
            ExportArgs::parse(stream("sync")).expect("sync").form,
            ExportForm::Method
        );
        for refused in [
            "constructor",
            "sync, constructor",
            "constructor, ffi = false",
        ] {
            let error = ExportArgs::parse(stream(refused)).expect_err(refused);
            assert!(
                error
                    .to_string()
                    .contains("synchronous and has no native binding"),
                "{refused}: {error}"
            );
        }
        for refused in [
            "sync, constructor, ffi = false, test_only",
            "sync, constructor, ffi = false, js_name = \"a\"",
            "sync, constructor, ffi = false, bin = \"a\"",
            "sync, constructor, ffi = false, args = a::B",
            "sync, constructor, ffi = false, opens = a",
        ] {
            let error = ExportArgs::parse(stream(refused)).expect_err(refused);
            assert!(
                error.to_string().contains("takes only"),
                "{refused}: {error}"
            );
        }
        let twice = ExportArgs::parse(stream("sync, constructor, constructor, ffi = false"))
            .expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
    }

    #[test]
    fn export_reads_sync_and_surface_in_any_order() {
        assert_eq!(
            ExportArgs::parse(stream("")).expect("bare"),
            ExportArgs::default()
        );
        let both = ExportArgs::parse(stream("surface = \"s\", sync")).expect("both");
        assert!(both.sync);
        assert_eq!(both.surface.as_deref(), Some("s"));
        let sync = ExportArgs::parse(stream("sync")).expect("sync");
        assert!(sync.sync);
        assert_eq!(sync.surface, None);
    }

    #[test]
    fn export_takes_local_and_refuses_it_beside_sync() {
        let local = ExportArgs::parse(stream("local")).expect("local");
        assert!(local.local);
        assert!(!local.sync);
        for both in ["local, sync", "sync, local"] {
            let error = ExportArgs::parse(stream(both)).expect_err("both");
            assert!(
                error.to_string().contains("already sends nothing"),
                "{error}"
            );
        }
        let twice = ExportArgs::parse(stream("local, local")).expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
    }

    #[test]
    fn export_refuses_unknown_and_repeated_arguments() {
        let unknown = ExportArgs::parse(stream("blocking")).expect_err("unknown");
        assert!(unknown.to_string().contains("expected `sync`"), "{unknown}");
        let marked = ExportArgs::parse(stream("sync, test_only")).expect("marked");
        assert_eq!(marked.audience, ExportAudience::TestOnly);
        let twice_marked = ExportArgs::parse(stream("test_only, test_only")).expect_err("twice");
        assert!(
            twice_marked.to_string().contains("given twice"),
            "{twice_marked}"
        );
        let twice_sync = ExportArgs::parse(stream("sync, sync")).expect_err("twice");
        assert!(
            twice_sync.to_string().contains("given twice"),
            "{twice_sync}"
        );
        let twice_surface =
            ExportArgs::parse(stream("surface = \"a\", surface = \"b\"")).expect_err("twice");
        assert!(twice_surface.to_string().contains("given twice"));
    }

    #[test]
    fn error_type_reads_its_emitter() {
        let parsed = ErrorArgs::parse(stream("emitter = \"widgets\"")).expect("ok");
        assert_eq!(parsed.emitter, "widgets");
        let missing = ErrorArgs::parse(stream("")).expect_err("missing");
        assert!(missing.to_string().contains("needs `emitter"), "{missing}");
        let unknown = ErrorArgs::parse(stream("code = \"x\"")).expect_err("unknown");
        assert!(
            unknown.to_string().contains("expected `emitter"),
            "{unknown}"
        );
    }

    #[test]
    fn error_variant_reads_code_and_platform() {
        let parsed =
            ErrorVariantArgs::parse(stream("code = \"WIDGET_GONE\", platform = \"NOT_FOUND\""))
                .expect("ok");
        assert_eq!(parsed.code, "WIDGET_GONE");
        assert_eq!(parsed.platform, "NOT_FOUND");
        let no_platform = ErrorVariantArgs::parse(stream("code = \"X\"")).expect_err("platform");
        assert!(no_platform.to_string().contains("needs `platform"));
        let no_code = ErrorVariantArgs::parse(stream("platform = \"X\"")).expect_err("code");
        assert!(no_code.to_string().contains("needs `code"));
        let unknown = ErrorVariantArgs::parse(stream("emitter = \"X\"")).expect_err("unknown");
        assert!(unknown.to_string().contains("expected `code"), "{unknown}");
    }

    #[test]
    fn a_host_marker_takes_only_proto_besides_host() {
        let marker = is_host_marker(&attr("#[client(host, proto = pb)]")).expect("marker");
        assert!(marker.host && marker.surface.is_empty() && !marker.object);
        assert_eq!(marker.proto.as_deref(), Some("pb"));
        for text in [
            "#[client(host, object)]",
            "#[client(host, surface = \"s\")]",
        ] {
            let refused = is_host_marker(&attr(text)).expect_err(text).to_string();
            assert!(refused.contains("takes only `proto"), "{refused}");
        }
        for text in [
            "#[client(host, credential)]",
            "#[client(host, host)]",
            "#[client(surface = \"s\")]",
        ] {
            assert!(is_host_marker(&attr(text)).is_err(), "{text}");
        }
        assert!(is_object_marker(&attr("#[client(object, host)]")).is_err());
    }

    #[test]
    fn the_object_marker_takes_only_credential_besides_object() {
        let plain = is_object_marker(&attr("#[client(object)]")).expect("marker");
        assert!(plain.object && !plain.credential);
        let source = is_object_marker(&attr("#[client(object, credential)]")).expect("marker");
        assert!(source.object && source.credential);
        let twice = is_object_marker(&attr("#[client(object, credential, credential)]"))
            .expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
        let on_impl = ClientArgs::parse(stream("object, credential, surface = \"s\""))
            .expect_err("an impl does not take `credential`");
        assert!(
            on_impl.to_string().contains("unknown argument"),
            "{on_impl}"
        );
        for text in [
            "#[client(credential)]",
            "#[client]",
            "#[client(object, surface = \"s\")]",
            "#[client(from_host)]",
            "#[client(object, object)]",
        ] {
            assert!(is_object_marker(&attr(text)).is_err(), "{text}");
        }
    }

    #[test]
    fn ffi_false_is_read_on_an_export_an_object_and_its_impl() {
        assert!(!ExportArgs::parse(stream("sync")).expect("on").ffi_off);
        let export = ExportArgs::parse(stream("sync, ffi = false")).expect("export");
        assert!(export.sync && export.ffi_off);
        let marker = is_object_marker(&attr("#[client(object, ffi = false)]")).expect("marker");
        assert!(marker.object && marker.ffi_off && !marker.credential);
        let on_impl =
            ClientArgs::parse(stream("object, surface = \"s\", ffi = false")).expect("impl");
        assert!(on_impl.object && on_impl.ffi_off);
    }

    #[test]
    fn ffi_takes_only_false_once_and_a_client_impl_only_beside_object() {
        for (args, message) in [
            ("ffi = true", "write `ffi = false` or nothing"),
            ("ffi = false, ffi = false", "given twice"),
        ] {
            let refused = ExportArgs::parse(stream(args)).expect_err(args).to_string();
            assert!(refused.contains(message), "{refused}");
        }
        for args in ["ffi", "ffi = \"false\""] {
            assert!(ExportArgs::parse(stream(args)).is_err(), "{args}");
        }
        assert!(is_object_marker(&attr("#[client(object, ffi = true)]")).is_err());
        let plain = ClientArgs::parse(stream("surface = \"s\", ffi = false"))
            .expect_err("not an object")
            .to_string();
        assert!(
            plain.contains("goes on `#[client(object, ...)]`"),
            "{plain}"
        );
    }

    #[test]
    fn find_matches_the_last_path_segment() {
        let bare = attr("#[client(surface = \"bare\")]");
        let pathed = attr("#[api_bones_sdk::client(surface = \"pathed\")]");
        let other = attr("#[inline]");
        let attrs = [other, pathed];
        let found = find(&attrs, "client").expect("pathed");
        assert_eq!(
            tokens(found).expect("tokens").to_string(),
            "surface = \"pathed\""
        );
        let attrs = [bare];
        let found = find(&attrs, "client").expect("bare");
        assert_eq!(
            tokens(found).expect("tokens").to_string(),
            "surface = \"bare\""
        );
        assert!(find(&[], "client").is_none());
        assert!(find(&[attr("#[inline]")], "client").is_none());
    }

    #[test]
    fn tokens_of_a_bare_a_listed_and_a_named_attribute() {
        assert!(tokens(&attr("#[export]")).expect("bare").is_empty());
        let listed = tokens(&attr("#[export(sync)]")).expect("listed");
        assert_eq!(listed.to_string(), "sync");
        let named = tokens(&attr("#[export = \"x\"]")).expect_err("named");
        assert!(named.to_string().contains("in parentheses"), "{named}");
    }

    #[test]
    fn client_reads_its_proto_module_and_export_its_args_message() {
        let client = ClientArgs::parse(stream(
            "surface = \"s\", proto = generated::contract::sdk::v1",
        ))
        .expect("ok");
        assert_eq!(
            client.proto.as_deref(),
            Some("generated::contract::sdk::v1")
        );
        assert_eq!(
            ClientArgs::parse(stream("surface = \"s\""))
                .expect("ok")
                .proto,
            None
        );
        let twice = ClientArgs::parse(stream("surface = \"s\", proto = a::b, proto = c::d"))
            .expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
        let generic =
            ClientArgs::parse(stream("surface = \"s\", proto = a::B<C>")).expect_err("generic");
        assert!(
            generic.to_string().contains("no type arguments"),
            "{generic}"
        );

        let export = ExportArgs::parse(stream(
            "args = generated::contract::v1::GetWidgetRequest, sync",
        ))
        .expect("ok");
        assert_eq!(
            export.args.as_deref(),
            Some("generated::contract::v1::GetWidgetRequest")
        );
        assert!(export.sync);
        let twice = ExportArgs::parse(stream("args = a::B, args = a::C")).expect_err("twice");
        assert!(twice.to_string().contains("given twice"), "{twice}");
    }
}

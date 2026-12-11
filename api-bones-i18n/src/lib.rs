// SPDX-License-Identifier: MIT
//! Renders a refused call's typed error identity in the viewer's locale from
//! the owner's catalog.

mod args;
#[path = "build_api.rs"]
pub mod build;
mod catalog;
mod check;
#[cfg(feature = "descriptor")]
pub mod emitters;
mod format;
// This crate's `rust-version` is above the workspace `clippy.toml` minimum.
#[clippy::msrv = "1.88"]
mod frames;
mod locale;
mod localize;
mod parse;
pub mod states;
#[cfg(test)]
mod test_support;

pub use args::{
    ArgError, ArgRule, ArgValue, Args, MAX_ARGS, MAX_KEY_LEN, MAX_STRING_BYTES, error_args,
};
pub use catalog::{CatalogDigest, load_bones_catalog, platform_catalogs, register_catalog};
pub use check::{ArgDeclaration, ArgKind, Issue, Problem, check_catalog, check_error_catalogs};
pub use format::{Expected, FormatError, Message, ParseError, ParseErrorKind};
pub use locale::{
    ALIASES, DEFAULT_LOCALE, FORMAT_LOCALES, InvalidLanguageTag, KEPT_LOCALES, PLATFORM_LOCALES,
    UI_LOCALES, canonical_tag, match_locale, negotiate_locale, pick_content_locale,
};
pub use localize::{
    ErrorIdentity, Localizable, LocalizeError, LocalizeOptions, Localized, NotLoaded,
    PLATFORM_CODES, Resolved, Violation, localize, resolve,
};

#[doc(hidden)]
pub mod __private {
    pub use crate::catalog::Registration;
    pub use crate::frames::{pair_rows, pairs, triple_rows, triples};
    pub use inventory;
}

/// Embed the catalogs [`build::emit_error_catalogs`] found and register them
/// for `$emitter`: call it once in the emitter's library.
///
/// ```ignore
/// api_bones_i18n::error_catalogs!("payments");
/// ```
#[macro_export]
macro_rules! error_catalogs {
    ($emitter:literal) => {
        $crate::__private::inventory::submit! {
            $crate::__private::Registration {
                emitter: $emitter,
                catalogs: {
                    const TABLE: &str =
                        include_str!(concat!(env!("OUT_DIR"), "/error_catalogs.frames"));
                    const ROWS: [(&str, &str); $crate::__private::pair_rows(TABLE)] =
                        $crate::__private::pairs(TABLE);
                    &ROWS
                },
            }
        }
    };
}

/// The `(emitter, locale, json)` table `emitters::embed_and_check_error_catalogs`
/// (feature `descriptor`) wrote, as an expression of type `&[(&str, &str, &str)]`:
///
/// ```ignore
/// pub const ERROR_CATALOGS: &[(&str, &str, &str)] =
///     api_bones_i18n::emitter_error_catalogs!();
/// ```
#[macro_export]
macro_rules! emitter_error_catalogs {
    () => {{
        const TABLE: &str =
            include_str!(concat!(env!("OUT_DIR"), "/emitter_error_catalogs.frames"));
        const ROWS: [(&str, &str, &str); $crate::__private::triple_rows(TABLE)] =
            $crate::__private::triples(TABLE);
        &ROWS
    }};
}

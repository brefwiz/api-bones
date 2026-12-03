// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The expected text of an error catalog title.
//!
//! A feature states the text a refusal renders as the title the fixture
//! catalog holds for a code, with the marker `{"$catalog_title": {code,
//! locale, args}}` where the text goes. The direct lane and every generator
//! resolve the marker against the same catalog rows through this module, so
//! the text a suite expects is the text the Rust lane asserts.

use serde_json::Value;

use crate::program::Op;

/// The key of the marker an expected `text` holds in place of the title.
pub const CATALOG_TITLE_KEY: &str = "$catalog_title";

/// The emitter of the fixture catalogs: the prefix of every key they hold.
pub const CATALOG_EMITTER: &str = "api-bones-test-service";

/// Whether a lane loads the locale before it renders a refusal whose golden
/// outcome is of kind `golden_kind`. A render the golden records as `refused`
/// is the formatter's own refusal (an unknown time zone, a locale that is not
/// loaded): nothing is loaded first. Any other render is of a locale made
/// renderable by loading it first.
#[must_use]
pub fn loads_before_render(golden_kind: &str) -> bool {
    golden_kind != "refused"
}

/// `op` with the catalog-title marker of its expected text replaced by the
/// title the catalog `rows` (`emitter`, `locale`, JSON) hold, or `None` when it
/// holds no marker.
///
/// # Errors
/// When the marker names a locale, or a code, the rows lack, or an argument
/// that is not text.
pub fn with_catalog_title(op: &Op, rows: &[(&str, &str, &str)]) -> Result<Option<Op>, String> {
    let Op::ExpectValue { of, fields } = op else {
        return Ok(None);
    };
    let Some(marker) = fields
        .get("text")
        .and_then(|text| text.get(CATALOG_TITLE_KEY))
    else {
        return Ok(None);
    };
    let title = catalog_title(rows, marker)?;
    let mut fields = fields.clone();
    fields["text"] = Value::String(title);
    Ok(Some(Op::ExpectValue {
        of: of.clone(),
        fields,
    }))
}

/// The title the catalog `rows` hold for the code of `marker` in its locale,
/// with the string arguments of the marker put in place of their placeholders.
///
/// # Errors
/// When the marker names no code or locale, the rows lack the locale or the
/// code, or an argument is not text.
pub fn catalog_title(rows: &[(&str, &str, &str)], marker: &Value) -> Result<String, String> {
    let named = |key: &str| {
        marker[key]
            .as_str()
            .ok_or_else(|| format!("the catalog title names no `{key}`"))
    };
    let (code, locale) = (named("code")?, named("locale")?);
    let json = rows
        .iter()
        .find(|(emitter, row_locale, _)| *emitter == CATALOG_EMITTER && *row_locale == locale)
        .map(|(_, _, json)| *json)
        .ok_or_else(|| format!("the fixture catalog holds no locale `{locale}`"))?;
    let catalog: Value = serde_json::from_str(json)
        .map_err(|error| format!("the `{locale}` fixture catalog does not parse: {error}"))?;
    let key = format!("{CATALOG_EMITTER}.errors.{code}.title");
    let mut title = catalog[key.as_str()]
        .as_str()
        .ok_or_else(|| format!("the `{locale}` fixture catalog holds no `{key}`"))?
        .replace("''", "'");
    for (name, value) in marker["args"].as_object().into_iter().flatten() {
        let value = value
            .as_str()
            .ok_or_else(|| format!("the argument `{name}` of the `{locale}` title is not text"))?;
        title = title.replace(&format!("{{{name}}}"), value);
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ROWS: &[(&str, &str, &str)] = &[
        (
            "api-bones-test-service",
            "fr",
            r#"{"api-bones-test-service.errors.WIDGET_LOCKED.title": "Widget verrouillé par {holder}"}"#,
        ),
        ("api-bones-test-service", "xx", "not json"),
        ("bones", "de", "{}"),
    ];

    fn marker(code: &str, locale: &str) -> Value {
        json!({"code": code, "locale": locale, "args": {"holder": "ada"}})
    }

    fn expected(text: &Value) -> Op {
        Op::ExpectValue {
            of: "w".to_owned(),
            fields: json!({"text": text, "hint": "h"}),
        }
    }

    #[test]
    fn a_catalog_title_is_the_title_with_its_arguments_in_place() {
        assert_eq!(
            catalog_title(ROWS, &marker("WIDGET_LOCKED", "fr")).unwrap(),
            "Widget verrouillé par ada"
        );
    }

    #[test]
    fn a_catalog_title_the_rows_lack_is_refused() {
        let missing_locale = catalog_title(ROWS, &marker("WIDGET_LOCKED", "de")).unwrap_err();
        assert!(
            missing_locale.contains("no locale `de`"),
            "{missing_locale}"
        );
        let missing_code = catalog_title(ROWS, &marker("WIDGET_RETIRED", "fr")).unwrap_err();
        assert!(missing_code.contains("WIDGET_RETIRED"), "{missing_code}");
        let nameless = catalog_title(ROWS, &json!({"locale": "fr"})).unwrap_err();
        assert!(nameless.contains("`code`"), "{nameless}");
        let unparsed = catalog_title(ROWS, &marker("WIDGET_LOCKED", "xx")).unwrap_err();
        assert!(
            unparsed.contains("`xx`") && unparsed.contains("parse"),
            "{unparsed}"
        );
        let numbered = json!({"code": "WIDGET_LOCKED", "locale": "fr", "args": {"holder": 7}});
        let not_text = catalog_title(ROWS, &numbered).unwrap_err();
        assert!(not_text.contains("`holder`"), "{not_text}");
    }

    #[test]
    fn an_expected_value_with_the_marker_gets_the_title_and_keeps_its_other_fields() {
        let marked = expected(&json!({CATALOG_TITLE_KEY: marker("WIDGET_LOCKED", "fr")}));
        assert_eq!(
            with_catalog_title(&marked, ROWS).unwrap(),
            Some(expected(&json!("Widget verrouillé par ada")))
        );
    }

    #[test]
    fn a_marker_the_rows_cannot_resolve_is_an_error_not_a_pass_through() {
        let marked = expected(&json!({CATALOG_TITLE_KEY: marker("WIDGET_LOCKED", "de")}));
        let error = with_catalog_title(&marked, ROWS).unwrap_err();
        assert!(error.contains("`de`"), "{error}");
    }

    #[test]
    fn a_render_loads_its_locale_first_unless_the_formatter_refused_it() {
        assert!(!loads_before_render("refused"));
        assert!(loads_before_render("value"));
        assert!(loads_before_render("unit"));
        assert!(loads_before_render(""));
    }

    #[test]
    fn only_an_expected_value_with_the_marker_is_resolved() {
        let plain = expected(&json!("Hello"));
        assert_eq!(with_catalog_title(&plain, ROWS).unwrap(), None);
        assert_eq!(with_catalog_title(&Op::ObjectCollect, ROWS).unwrap(), None);
    }
}

// SPDX-License-Identifier: MIT
//! The length-framed catalog tables a build helper writes under `OUT_DIR`, and
//! the const decoders the table macros evaluate over them.
//!
//! A table is a header of decimal counts, each ended by `;`, then one frame per
//! string: its length in bytes, `:`, the string. A frame is read by length, so
//! a string may hold any character, the delimiters included.
//!
//! - `(locale, json)`: `<rows>;`, then a locale and a json frame per row.
//! - `(emitter, locale, json)`: `<emitters>;<locales>;`, then a name frame per
//!   emitter, then a locale and a json frame per locale. Each catalog is held
//!   once and its rows list it under every emitter, locale by locale.
//!
//! Strings are cut with `str::split_at`, which checks the boundary only, so
//! decoding costs the compiler nothing per byte of catalog.

/// The decimal number at the head of `rest`, and what follows its `end`.
const fn number(rest: &'static str, end: u8) -> (usize, &'static str) {
    let bytes = rest.as_bytes();
    let mut value = 0;
    let mut at = 0;
    while bytes[at] != end {
        assert!(bytes[at].is_ascii_digit(), "malformed catalog table");
        value = value * 10 + (bytes[at] - b'0') as usize;
        at += 1;
    }
    (value, rest.split_at(at + 1).1)
}

/// The string of the frame at the head of `rest`, and what follows it.
const fn frame(rest: &'static str) -> (&'static str, &'static str) {
    let (length, rest) = number(rest, b':');
    rest.split_at(length)
}

/// How many rows a `(locale, json)` table holds.
///
/// # Panics
///
/// When `table` does not start with a count.
#[must_use]
pub const fn pair_rows(table: &'static str) -> usize {
    number(table, b';').0
}

/// The rows of a `(locale, json)` table of [`pair_rows`] rows.
///
/// # Panics
///
/// When `table` is not such a table of `N` rows: in a const, a build error.
#[must_use]
pub const fn pairs<const N: usize>(table: &'static str) -> [(&'static str, &'static str); N] {
    let (count, mut rest) = number(table, b';');
    assert!(count == N, "catalog table of another row count");
    let mut rows = [("", ""); N];
    let mut row = 0;
    while row < N {
        let (locale, tail) = frame(rest);
        let (json, tail) = frame(tail);
        rows[row] = (locale, json);
        rest = tail;
        row += 1;
    }
    assert!(rest.is_empty(), "catalog table holds more than its rows");
    rows
}

/// How many rows an `(emitter, locale, json)` table holds.
///
/// # Panics
///
/// When `table` does not start with two counts.
#[must_use]
pub const fn triple_rows(table: &'static str) -> usize {
    let (emitters, rest) = number(table, b';');
    emitters * number(rest, b';').0
}

/// The rows of an `(emitter, locale, json)` table of [`triple_rows`] rows.
///
/// # Panics
///
/// When `table` is not such a table of `N` rows: in a const, a build error.
#[must_use]
pub const fn triples<const N: usize>(
    table: &'static str,
) -> [(&'static str, &'static str, &'static str); N] {
    let (emitters, rest) = number(table, b';');
    let (locales, names) = number(rest, b';');
    assert!(
        emitters * locales == N,
        "catalog table of another row count"
    );
    let mut rest = names;
    let mut skipped = 0;
    while skipped < emitters {
        rest = frame(rest).1;
        skipped += 1;
    }
    let mut rows = [("", "", ""); N];
    let mut row = 0;
    let mut read = 0;
    while read < locales {
        let (locale, tail) = frame(rest);
        let (json, tail) = frame(tail);
        let mut next_name = names;
        let mut listed = 0;
        while listed < emitters {
            let (name, tail) = frame(next_name);
            rows[row] = (name, locale, json);
            next_name = tail;
            row += 1;
            listed += 1;
        }
        rest = tail;
        read += 1;
    }
    assert!(rest.is_empty(), "catalog table holds more than its rows");
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::push_frame;

    /// Quotes, a backslash, a newline, multibyte characters and text that reads
    /// as a count and a frame header.
    const AWKWARD: &str = "{\"k\": \"\\\"é — 日本語 🎉\\\"\",\n\"d\": \"3:abc;2;\"}";

    fn table(header: &str, fields: &[&str]) -> &'static str {
        let mut table = header.to_owned();
        for field in fields {
            push_frame(&mut table, field);
        }
        table.leak()
    }

    #[test]
    fn a_frame_states_its_length_in_bytes() {
        assert_eq!(table("", &["é:;"]), "4:é:;");
        assert_eq!(table("", &[""]), "0:");
    }

    #[test]
    fn an_empty_pair_table_has_no_rows() {
        const ROWS: [(&str, &str); pair_rows("0;")] = pairs("0;");
        assert_eq!(ROWS, [] as [(&str, &str); 0]);
    }

    #[test]
    fn pairs_come_back_unchanged_whatever_they_hold() {
        let written = table("2;", &["en", AWKWARD, "fr", ""]);
        assert_eq!(pair_rows(written), 2);
        assert_eq!(pairs::<2>(written), [("en", AWKWARD), ("fr", "")]);
    }

    #[test]
    fn pairs_decode_in_a_const() {
        const TABLE: &str = "1;2:en7:{\"é\"1}";
        const ROWS: [(&str, &str); pair_rows(TABLE)] = pairs(TABLE);
        assert_eq!(ROWS, [("en", "{\"é\"1}")]);
    }

    #[test]
    fn an_empty_triple_table_has_no_rows() {
        const ROWS: [(&str, &str, &str); triple_rows("0;0;")] = triples("0;0;");
        assert_eq!(ROWS, [] as [(&str, &str, &str); 0]);
    }

    #[test]
    fn a_triple_table_of_no_emitter_lists_nothing() {
        let written = table("0;1;", &["en", "{}"]);
        assert_eq!(triple_rows(written), 0);
        assert_eq!(triples::<0>(written), [] as [(&str, &str, &str); 0]);
    }

    #[test]
    fn triples_list_each_catalog_under_every_emitter_locale_by_locale() {
        let written = table("2;2;", &["a:1", "b;", "en", AWKWARD, "fr", "{}"]);
        assert_eq!(triple_rows(written), 4);
        let rows = triples::<4>(written);
        assert_eq!(
            rows,
            [
                ("a:1", "en", AWKWARD),
                ("b;", "en", AWKWARD),
                ("a:1", "fr", "{}"),
                ("b;", "fr", "{}"),
            ]
        );
        assert!(std::ptr::eq(rows[0].2, rows[1].2));
    }

    #[test]
    #[should_panic(expected = "malformed catalog table")]
    fn a_count_that_is_not_decimal_is_refused() {
        let _ = pair_rows("x;");
    }

    #[test]
    #[should_panic(expected = "catalog table of another row count")]
    fn pairs_of_another_row_count_are_refused() {
        let _ = pairs::<1>("0;");
    }

    #[test]
    #[should_panic(expected = "catalog table of another row count")]
    fn triples_of_another_row_count_are_refused() {
        let _ = triples::<1>("0;0;");
    }

    #[test]
    #[should_panic(expected = "catalog table holds more than its rows")]
    fn pairs_followed_by_more_are_refused() {
        let _ = pairs::<0>("0;1:x");
    }

    #[test]
    #[should_panic(expected = "catalog table holds more than its rows")]
    fn triples_followed_by_more_are_refused() {
        let _ = triples::<0>("0;0;1:x");
    }
}

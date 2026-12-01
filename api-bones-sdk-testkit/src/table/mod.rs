// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The step table: every step text of a feature, matched by a cucumber
//! expression, lowered by a pure function to ops.
//!
//! A row does no I/O and knows no language. It reads the literals of its step
//! (only Rust parses them) and emits [`Op`]s; the registers of the scenario
//! resolve "the list", "the watch", "the pending read" and "the opened SDK".

pub mod fixture;
mod fleet;
mod host;
mod rows;

use std::fmt;
use std::str::FromStr;

use regex::Regex;

use crate::compile::{CompileError, Regs};
use crate::program::{Kind, Op};

/// The values a step's expression captured, in order.
#[derive(Debug, Clone, Default)]
pub struct Captures(Vec<String>);

impl Captures {
    /// The `i`-th capture as text.
    ///
    /// # Panics
    /// When the row's expression has fewer captures: a defect of the row.
    #[must_use]
    pub fn s(&self, i: usize) -> String {
        self.0[i].clone()
    }

    /// The `i`-th capture parsed as `T`.
    ///
    /// # Errors
    /// When the text is not a `T`.
    pub fn n<T: FromStr>(&self, i: usize) -> Result<T, CompileError> {
        self.0[i]
            .parse()
            .map_err(|_| CompileError::Build(format!("`{}` is not a number", self.0[i])))
    }
}

/// How a row lowers its step.
pub type Build = fn(&Captures, &mut Regs) -> Result<Vec<Op>, CompileError>;

/// One row of the table.
#[derive(Clone, Copy)]
pub struct Row {
    /// The cucumber expression of the step text.
    pub pattern: &'static str,
    /// The runner of the step.
    pub kind: Kind,
    /// The lowering.
    pub build: Build,
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("pattern", &self.pattern)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// The compiled form of a cucumber expression.
#[derive(Debug, Clone)]
pub struct Pattern(Regex);

impl Pattern {
    /// Compiles a cucumber expression: `{string}`, `{int}`, `{word}` and the
    /// escapes `\(` and `\)`.
    ///
    /// # Errors
    /// When the expression is not one.
    pub fn new(expression: &str) -> Result<Self, CompileError> {
        let mut regex = String::from("^");
        let mut literal = String::new();
        let mut rest = expression;
        let flush = |literal: &mut String, regex: &mut String| {
            regex.push_str(&regex::escape(literal));
            literal.clear();
        };
        while let Some(c) = rest.chars().next() {
            if let Some(tail) = rest.strip_prefix("{string}") {
                flush(&mut literal, &mut regex);
                regex.push_str("\"([^\"]*)\"");
                rest = tail;
            } else if let Some(tail) = rest.strip_prefix("{int}") {
                flush(&mut literal, &mut regex);
                regex.push_str("(-?[0-9]+)");
                rest = tail;
            } else if let Some(tail) = rest.strip_prefix("{word}") {
                flush(&mut literal, &mut regex);
                regex.push_str("([^ ]+)");
                rest = tail;
            } else if let Some(tail) = rest.strip_prefix('(') {
                let Some((optional, after)) = tail.split_once(')') else {
                    return Err(CompileError::Build(format!(
                        "`{expression}` opens a parenthesis it never closes"
                    )));
                };
                flush(&mut literal, &mut regex);
                regex.push_str("(?:");
                regex.push_str(&regex::escape(optional));
                regex.push_str(")?");
                rest = after;
            } else if let Some(tail) = rest.strip_prefix('\\') {
                let escaped = tail.chars().next().ok_or_else(|| {
                    CompileError::Build(format!("`{expression}` ends in a bare backslash"))
                })?;
                literal.push(escaped);
                rest = &tail[escaped.len_utf8()..];
            } else {
                literal.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        flush(&mut literal, &mut regex);
        regex.push('$');
        Regex::new(&regex)
            .map(Self)
            .map_err(|error| CompileError::Build(format!("`{expression}`: {error}")))
    }

    /// The captures when `text` matches.
    #[must_use]
    pub fn captures(&self, text: &str) -> Option<Captures> {
        self.0.captures(text).map(|found| {
            Captures(
                found
                    .iter()
                    .skip(1)
                    .map(|group| group.map_or_else(String::new, |m| m.as_str().to_owned()))
                    .collect(),
            )
        })
    }
}

/// Every row of the table.
#[must_use]
pub fn rows() -> &'static [Row] {
    rows::table()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_captures_strings_numbers_and_words() {
        let pattern =
            Pattern::new("the {word} server refuses the first {int} requests as {string}").unwrap();
        let caught = pattern
            .captures("the widgets server refuses the first 2 requests as \"unavailable\"")
            .unwrap();
        assert_eq!(caught.s(0), "widgets");
        assert_eq!(caught.n::<usize>(1).unwrap(), 2);
        assert_eq!(caught.s(2), "unavailable");
    }

    #[test]
    fn an_escaped_parenthesis_is_literal_and_the_text_is_anchored() {
        let pattern = Pattern::new("the server saw {int} request\\(s\\)").unwrap();
        assert!(pattern.captures("the server saw 3 request(s)").is_some());
        assert!(pattern.captures("the server saw 3 requests").is_none());
        assert!(
            pattern
                .captures("then the server saw 3 request(s)")
                .is_none()
        );
        assert!(
            pattern
                .captures("the server saw 3 request(s) again")
                .is_none()
        );
    }

    #[test]
    fn an_optional_group_may_be_there_or_not() {
        let pattern = Pattern::new("started {int} client span(s) named {string}").unwrap();
        assert!(
            pattern
                .captures("started 1 client span named \"a\"")
                .is_some()
        );
        assert!(
            pattern
                .captures("started 2 client spans named \"a\"")
                .is_some()
        );
        assert!(Pattern::new("open (").is_err());
    }

    #[test]
    fn a_capture_that_is_not_a_number_is_a_compile_error() {
        let caught = Captures(vec!["x".into()]);
        assert!(caught.n::<u32>(0).is_err());
    }

    #[test]
    fn a_bare_trailing_backslash_is_a_compile_error() {
        let Err(CompileError::Build(text)) = Pattern::new("ends in a slash \\") else {
            panic!("compiled");
        };
        assert_eq!(text, "`ends in a slash \\` ends in a bare backslash");
    }

    #[test]
    fn an_unclosed_parenthesis_names_the_expression() {
        let Err(CompileError::Build(text)) = Pattern::new("open (never") else {
            panic!("compiled");
        };
        assert_eq!(text, "`open (never` opens a parenthesis it never closes");
    }

    #[test]
    fn a_row_prints_its_pattern_and_kind_but_not_its_lowering() {
        let row = Row {
            pattern: "a step",
            kind: Kind::Sdk,
            build: |_, _| Ok(vec![]),
        };
        assert_eq!(
            format!("{row:?}"),
            "Row { pattern: \"a step\", kind: Sdk, .. }"
        );
        assert_eq!(
            (row.build)(&Captures::default(), &mut Regs::default()),
            Ok(vec![])
        );
    }

    #[test]
    fn an_unmatched_optional_group_captures_nothing_and_a_missing_number_is_named() {
        let pattern = Pattern::new("a thing(s) {string}").unwrap();
        let caught = pattern.captures("a thing \"x\"").unwrap();
        assert_eq!(caught.s(0), "x");
        let bad = Captures(vec!["abc".into()]).n::<u32>(0).unwrap_err();
        assert_eq!(bad.to_string(), "`abc` is not a number");
    }

    #[test]
    fn every_row_of_the_table_is_an_expression_that_compiles() {
        let broken: Vec<&str> = rows()
            .iter()
            .filter(|row| Pattern::new(row.pattern).is_err())
            .map(|row| row.pattern)
            .collect();
        assert_eq!(broken, Vec::<&str>::new());
    }
}

// SPDX-License-Identifier: MIT
//! The grammar of the `MessageFormat` subset. `build.rs` compiles this file
//! too, so it depends on nothing else of the crate.

use std::fmt;

use icu_plurals::PluralCategory;

/// The longest argument name.
pub const MAX_KEY_LEN: usize = 64;
const MAX_DEPTH: usize = 16;
const MAX_EXACT: i64 = 9_007_199_254_740_991;

pub(crate) fn key_ok(key: &str) -> bool {
    let mut chars = key.chars();
    key.len() <= MAX_KEY_LEN
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The nodes of `pattern`.
///
/// # Errors
///
/// [`ParseError`] when the pattern uses anything outside the subset.
pub(crate) fn parse(pattern: &str) -> Result<Vec<Node>, ParseError> {
    let mut parser = Parser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    parser.nodes(0, false, false)
}

/// Why a pattern did not parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseErrorKind {
    /// A `{` or `}` without its partner, or a placeholder cut short.
    UnbalancedBraces,
    /// Syntax the subset does not have where a token was expected.
    Malformed,
    /// A placeholder name outside the argument key format.
    InvalidArgumentName,
    /// A placeholder type outside the subset (`selectordinal`, `spellout`, ...).
    UnsupportedType,
    /// A style outside the subset, a `::` skeleton, or a date/time without a style.
    UnsupportedStyle,
    /// A plural `offset:`.
    PluralOffset,
    /// A selector that is not `=N`, a plural category, or a select word.
    InvalidSelector,
    /// The same selector twice in one plural or select.
    DuplicateSelector,
    /// A plural or select without an `other` branch.
    MissingOther,
    /// Placeholders nested deeper than the parser accepts.
    NestingTooDeep,
}

/// A pattern outside the subset, with the character offset where it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError {
    /// What was wrong.
    pub kind: ParseErrorKind,
    /// The offset, in characters, into the pattern.
    pub offset: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "message pattern not supported at {}: {:?}",
            self.offset, self.kind
        )
    }
}

impl core::error::Error for ParseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateStyle {
    Short,
    Medium,
    Long,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeStyle {
    Short,
    Medium,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Key {
    Exact(i64),
    Category(PluralCategory),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Text(String),
    Arg(String),
    Pound,
    Number {
        arg: String,
        percent: bool,
    },
    Date {
        arg: String,
        style: DateStyle,
    },
    Time {
        arg: String,
        style: TimeStyle,
    },
    Plural {
        arg: String,
        branches: Vec<(Key, Vec<Node>)>,
        other: Vec<Node>,
    },
    Select {
        arg: String,
        branches: Vec<(String, Vec<Node>)>,
        other: Vec<Node>,
    },
}

/// The non-`other` branches of a plural or select, and its `other` body.
type Branches = (Vec<(String, Vec<Node>)>, Vec<Node>);

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn err<T>(&self, kind: ParseErrorKind) -> Result<T, ParseError> {
        Err(ParseError {
            kind,
            offset: self.pos,
        })
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: char, kind: ParseErrorKind) -> Result<(), ParseError> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            self.err(kind)
        }
    }

    fn word(&mut self, stop: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(|c| !stop(c)) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    /// Message text and placeholders up to the closing `}` of the enclosing
    /// branch (left unconsumed) or the end of the pattern.
    fn nodes(
        &mut self,
        depth: usize,
        nested: bool,
        in_plural: bool,
    ) -> Result<Vec<Node>, ParseError> {
        if depth > MAX_DEPTH {
            return self.err(ParseErrorKind::NestingTooDeep);
        }
        let mut nodes = Vec::new();
        let mut text = String::new();
        let flush = |text: &mut String, nodes: &mut Vec<Node>| {
            if !text.is_empty() {
                nodes.push(Node::Text(std::mem::take(text)));
            }
        };
        loop {
            match self.peek() {
                None if nested => return self.err(ParseErrorKind::UnbalancedBraces),
                None => break,
                Some('}') if nested => break,
                Some('}') => return self.err(ParseErrorKind::UnbalancedBraces),
                Some('{') => {
                    flush(&mut text, &mut nodes);
                    nodes.push(self.placeholder(depth)?);
                }
                Some('#') if in_plural => {
                    flush(&mut text, &mut nodes);
                    nodes.push(Node::Pound);
                    self.pos += 1;
                }
                Some('\'') => self.quote(in_plural, &mut text),
                Some(c) => {
                    text.push(c);
                    self.pos += 1;
                }
            }
        }
        flush(&mut text, &mut nodes);
        Ok(nodes)
    }

    /// ICU apostrophe quoting: `''` is an apostrophe; an apostrophe before
    /// `{`, `}` (or `#` inside a plural) quotes up to the next single
    /// apostrophe; any other apostrophe is literal.
    fn quote(&mut self, in_plural: bool, text: &mut String) {
        match self.peek_at(1) {
            Some('\'') => {
                text.push('\'');
                self.pos += 2;
            }
            Some('{' | '}') => self.quoted(text),
            Some('#') if in_plural => self.quoted(text),
            _ => {
                text.push('\'');
                self.pos += 1;
            }
        }
    }

    fn quoted(&mut self, text: &mut String) {
        self.pos += 1;
        while let Some(c) = self.peek() {
            self.pos += 1;
            if c != '\'' {
                text.push(c);
            } else if self.peek() == Some('\'') {
                text.push('\'');
                self.pos += 1;
            } else {
                return;
            }
        }
    }

    fn placeholder(&mut self, depth: usize) -> Result<Node, ParseError> {
        self.pos += 1;
        self.skip_ws();
        let arg = self.word(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        if !key_ok(&arg) {
            return self.err(ParseErrorKind::InvalidArgumentName);
        }
        self.skip_ws();
        match self.peek() {
            Some('}') => {
                self.pos += 1;
                return Ok(Node::Arg(arg));
            }
            Some(',') => self.pos += 1,
            Some(_) => return self.err(ParseErrorKind::Malformed),
            None => return self.err(ParseErrorKind::UnbalancedBraces),
        }
        self.skip_ws();
        if self.peek().is_none() {
            return self.err(ParseErrorKind::UnbalancedBraces);
        }
        let kind = self.word(|c| !c.is_ascii_alphabetic());
        self.skip_ws();
        match kind.as_str() {
            "number" => self.number(arg),
            "date" => {
                let style = match self.style()?.as_str() {
                    "short" => DateStyle::Short,
                    "medium" => DateStyle::Medium,
                    "long" => DateStyle::Long,
                    "full" => DateStyle::Full,
                    _ => return self.err(ParseErrorKind::UnsupportedStyle),
                };
                Ok(Node::Date { arg, style })
            }
            "time" => {
                let style = match self.style()?.as_str() {
                    "short" => TimeStyle::Short,
                    "medium" => TimeStyle::Medium,
                    _ => return self.err(ParseErrorKind::UnsupportedStyle),
                };
                Ok(Node::Time { arg, style })
            }
            "plural" => self
                .branches(depth, true)
                .map(|(branches, other)| Node::Plural {
                    arg,
                    branches: branches
                        .into_iter()
                        .map(|(selector, body)| (plural_key(&selector), body))
                        .collect(),
                    other,
                }),
            "select" => self
                .branches(depth, false)
                .map(|(branches, other)| Node::Select {
                    arg,
                    branches,
                    other,
                }),
            _ => self.err(ParseErrorKind::UnsupportedType),
        }
    }

    fn number(&mut self, arg: String) -> Result<Node, ParseError> {
        let percent = match self.peek() {
            Some('}') => false,
            Some(',') => {
                self.pos += 1;
                self.skip_ws();
                if self.word(|c| c.is_whitespace() || c == '}' || c == ',') != "percent" {
                    return self.err(ParseErrorKind::UnsupportedStyle);
                }
                true
            }
            Some(_) => return self.err(ParseErrorKind::Malformed),
            None => return self.err(ParseErrorKind::UnbalancedBraces),
        };
        self.skip_ws();
        self.eat('}', ParseErrorKind::Malformed)?;
        Ok(Node::Number { arg, percent })
    }

    /// The mandatory `, style }` tail of a date or time placeholder.
    fn style(&mut self) -> Result<String, ParseError> {
        match self.peek() {
            Some(',') => self.pos += 1,
            Some('}') => return self.err(ParseErrorKind::UnsupportedStyle),
            Some(_) => return self.err(ParseErrorKind::Malformed),
            None => return self.err(ParseErrorKind::UnbalancedBraces),
        }
        self.skip_ws();
        let style = self.word(|c| c.is_whitespace() || c == '}' || c == ',');
        self.skip_ws();
        self.eat('}', ParseErrorKind::UnsupportedStyle)?;
        Ok(style)
    }

    /// The `, selector {body} ... }` tail of a plural or select.
    fn branches(&mut self, depth: usize, plural: bool) -> Result<Branches, ParseError> {
        self.eat(',', ParseErrorKind::Malformed)?;
        let mut branches: Vec<(String, Vec<Node>)> = Vec::new();
        let mut other = None;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                None => return self.err(ParseErrorKind::UnbalancedBraces),
                Some(_) => {}
            }
            let selector = self.word(|c| c.is_whitespace() || c == '{' || c == '}');
            if selector.is_empty() {
                return self.err(ParseErrorKind::Malformed);
            }
            if plural {
                if selector == "offset" || selector.starts_with("offset:") {
                    return self.err(ParseErrorKind::PluralOffset);
                }
                if !valid_plural_selector(&selector) {
                    return self.err(ParseErrorKind::InvalidSelector);
                }
            }
            self.skip_ws();
            self.eat('{', ParseErrorKind::Malformed)?;
            let body = self.nodes(depth + 1, true, plural)?;
            self.eat('}', ParseErrorKind::UnbalancedBraces)?;
            let duplicate = branches.iter().any(|(s, _)| *s == selector)
                || (selector == "other" && other.is_some());
            if duplicate {
                return self.err(ParseErrorKind::DuplicateSelector);
            }
            if selector == "other" {
                other = Some(body);
            } else {
                branches.push((selector, body));
            }
        }
        match other {
            Some(other) => Ok((branches, other)),
            None => self.err(ParseErrorKind::MissingOther),
        }
    }
}

fn valid_plural_selector(selector: &str) -> bool {
    match selector.strip_prefix('=') {
        Some(digits) => {
            !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && digits.parse::<i64>().is_ok_and(|n| n <= MAX_EXACT)
        }
        None => matches!(selector, "zero" | "one" | "two" | "few" | "many" | "other"),
    }
}

/// Only called with selectors [`valid_plural_selector`] accepted.
fn plural_key(selector: &str) -> Key {
    if let Some(digits) = selector.strip_prefix('=') {
        return Key::Exact(digits.parse().unwrap_or(0));
    }
    Key::Category(match selector {
        "zero" => PluralCategory::Zero,
        "one" => PluralCategory::One,
        "two" => PluralCategory::Two,
        "few" => PluralCategory::Few,
        "many" => PluralCategory::Many,
        _ => PluralCategory::Other,
    })
}

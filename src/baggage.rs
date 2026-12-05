// SPDX-License-Identifier: MIT
//! The bounds of a W3C `baggage` header.
//!
//! A member is `key=value[;pkey[=pvalue]]...`: each key an RFC 9110 token, each
//! value a run of baggage octets in which every `%` is followed by two hex
//! digits. A bounded header holds the valid members in input order, each taken
//! when it still fits 64 members and 8192 bytes. Whitespace around the parts of
//! a member is removed and every other byte is kept: duplicate keys stay and
//! nothing is percent-decoded. A member that is malformed or does not fit is
//! dropped whole, and bounding never fails.
//!
//! The header is telemetry context from the caller: a server never authorizes
//! or chooses a tenant by it.
//!
//! # Example
//!
//! ```rust
//! let mut headers = http::HeaderMap::new();
//! headers.append("baggage", http::HeaderValue::from_static("a=b=c, bad=%zz"));
//! headers.append("baggage", http::HeaderValue::from_static("d=1"));
//!
//! let bounded = api_bones::baggage::bound(&headers).unwrap();
//! assert_eq!(bounded, "a=b=c,d=1");
//! ```

#[cfg(all(not(feature = "std"), feature = "alloc"))]
use alloc::string::String;

use http::{HeaderMap, HeaderValue};

/// The most members a header carries.
const MAX_MEMBERS: usize = 64;
/// The most bytes a header value takes, separators included.
const MAX_BYTES: usize = 8192;

/// The one `baggage` header to forward for `headers`: its `baggage` headers,
/// joined with `,` in order and bounded; `None` when no member is taken.
#[must_use]
pub fn bound(headers: &HeaderMap) -> Option<HeaderValue> {
    let members = headers
        .get_all("baggage")
        .iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .filter_map(|member| core::str::from_utf8(member).ok());
    take(members).and_then(|header| HeaderValue::try_from(header).ok())
}

/// The header value the `baggage` text yields, bounded; `None` when no member
/// is taken.
#[must_use]
pub fn bound_text(text: &str) -> Option<String> {
    take(text.split(','))
}

/// The key of each member of a bounded header value, in header order.
pub fn keys(bounded: &str) -> impl Iterator<Item = &str> {
    bounded
        .split(',')
        .filter_map(|member| member.split_once('=').map(|(key, _)| key))
}

/// The valid `members` that fit both limits, joined with `,`.
fn take<'a>(members: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut header = String::new();
    let mut taken = 0;
    for member in members.filter_map(canonical) {
        if taken == MAX_MEMBERS {
            break;
        }
        let separator = usize::from(!header.is_empty());
        if header.len() + separator + member.len() > MAX_BYTES {
            continue;
        }
        if separator == 1 {
            header.push(',');
        }
        header.push_str(&member);
        taken += 1;
    }
    (taken > 0).then_some(header)
}

/// `member` as `key=value[;pkey[=pvalue]]...` with no whitespace; `None` when
/// it is empty or malformed.
fn canonical(member: &str) -> Option<String> {
    let mut parts = member.split(';');
    let (key, value) = parts.next()?.split_once('=')?;
    let mut canonical = String::from(token(key)?);
    canonical.push('=');
    canonical.push_str(octets(value)?);
    for property in parts {
        canonical.push(';');
        match property.split_once('=') {
            Some((key, value)) => {
                canonical.push_str(token(key)?);
                canonical.push('=');
                canonical.push_str(octets(value)?);
            }
            None => canonical.push_str(token(property)?),
        }
    }
    Some(canonical)
}

/// `text` without the optional whitespace (SP, HTAB) at its ends.
fn trim_ows(text: &str) -> &str {
    text.trim_matches([' ', '\t'])
}

/// The RFC 9110 token inside `text`.
fn token(text: &str) -> Option<&str> {
    let token = trim_ows(text);
    let valid = !token.is_empty()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte));
    valid.then_some(token)
}

/// The run of baggage octets inside `text`, each `%` followed by two hex
/// digits. An empty run is a value.
fn octets(text: &str) -> Option<&str> {
    let value = trim_ows(text);
    let bytes = value.as_bytes();
    let valid = bytes.iter().enumerate().all(|(at, byte)| match byte {
        b'%' => bytes
            .get(at + 1..at + 3)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)),
        0x21 | 0x23..=0x2B | 0x2D..=0x3A | 0x3C..=0x5B | 0x5D..=0x7E => true,
        _ => false,
    });
    valid.then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(values: &[&[u8]]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(
                "baggage",
                HeaderValue::from_bytes(value).expect("a header value"),
            );
        }
        headers
    }

    #[test]
    fn a_value_holding_equals_signs_is_unchanged() {
        let bounded = bound(&headers(&[b"a=b=c"])).expect("members");
        assert_eq!(bounded, "a=b=c");
    }

    #[test]
    fn members_keep_their_order() {
        let bounded = bound(&headers(&[b"z=1,a=2,z=3;p;q=%2F"])).expect("members");
        assert_eq!(bounded, "z=1,a=2,z=3;p;q=%2F");
    }

    #[test]
    fn repeated_headers_are_joined_in_order() {
        let bounded = bound(&headers(&[b"a=1,b=2", b"c=3"])).expect("members");
        assert_eq!(bounded, "a=1,b=2,c=3");
    }

    #[test]
    fn a_bad_member_is_dropped_and_its_neighbours_are_kept() {
        let bounded = bound(&headers(&[b"a=1,x=%zz,b=2", b"y=\xff", b"c=3"])).expect("members");
        assert_eq!(bounded, "a=1,b=2,c=3");
    }

    #[test]
    fn the_limits_hold_across_repeated_headers() {
        let first = [b"k=v".as_slice(); MAX_MEMBERS].join(&b',');
        let bounded = bound(&headers(&[&first, b"last=1"])).expect("members");
        assert_eq!(keys(bounded.to_str().expect("ASCII")).count(), MAX_MEMBERS);
        assert!(!keys(bounded.to_str().expect("ASCII")).any(|key| key == "last"));
    }

    #[test]
    fn no_usable_member_gives_no_header() {
        assert_eq!(bound(&HeaderMap::new()), None);
        assert_eq!(bound(&headers(&[b"", b"bad"])), None);
        assert_eq!(bound_text("bad"), None);
    }
}

// SPDX-License-Identifier: MIT
//! The W3C `baggage` header a call carries.
//!
//! The caller's text is parsed and bounded here, by
//! [`api_bones::baggage`], so every lane sends the same bytes.

pub(crate) use api_bones::baggage::keys as keys_of;

/// A canonical, non-empty `baggage` header value within both limits.
pub(crate) struct Baggage(String);

impl Baggage {
    /// The key of each member, in header order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
        keys_of(&self.0)
    }

    /// The header value.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

/// The header `text` yields; `None` when it is absent or holds no usable member.
pub(crate) fn parse(text: Option<&str>) -> Option<Baggage> {
    api_bones::baggage::bound_text(text?).map(Baggage)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn header(text: &str) -> Option<String> {
        parse(Some(text)).map(|baggage| {
            String::from_utf8(baggage.as_bytes().to_vec()).expect("a header is ASCII")
        })
    }

    /// A member of exactly `len` bytes under the one-byte key `key`.
    fn member(key: char, len: usize) -> String {
        format!("{key}={}", "v".repeat(len - 2))
    }

    #[test]
    fn a_valid_list_passes_canonicalized() {
        assert_eq!(
            header("userId=alice,isProduction=false").as_deref(),
            Some("userId=alice,isProduction=false")
        );
        assert_eq!(
            header("a=1;p;q=2,b=%2F=x,c=").as_deref(),
            Some("a=1;p;q=2,b=%2F=x,c=")
        );
    }

    #[test]
    fn optional_whitespace_is_trimmed() {
        assert_eq!(
            header(" \ta = 1 ; p ; q\t= 2 \t, b=2 ").as_deref(),
            Some("a=1;p;q=2,b=2")
        );
    }

    #[test]
    fn empty_members_are_dropped() {
        assert_eq!(header(",a=1,, \t ,b=2,").as_deref(), Some("a=1,b=2"));
    }

    #[test]
    fn each_malformed_member_is_dropped_whole() {
        for bad in [
            "bad key=2",
            "=2",
            "k(=2",
            "novalue",
            "x=a b",
            "x=\"q\"",
            "x=a\\b",
            "x=a\r\nb",
            "x=%zz",
            "x=%2",
            "x=%",
            "emoji=\u{e9}",
            "\u{e9}=1",
            "x=1;",
            "x=1;bad key",
            "x=1;p=a b",
            "x=1;=2",
        ] {
            assert_eq!(header(bad), None, "{bad:?}");
            assert_eq!(
                header(&format!("good=1,{bad},also=3")).as_deref(),
                Some("good=1,also=3"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_64th_member_is_kept_and_the_65th_is_dropped() {
        let members: Vec<String> = (1..=65).map(|n| format!("k{n}=v")).collect();
        let sent = header(&members.join(",")).expect("members");
        assert_eq!(sent, members[..64].join(","));
    }

    #[test]
    fn a_header_of_8192_bytes_is_kept_and_one_of_8193_is_not() {
        let first = member('a', 8000);
        let fits = member('b', 191);
        let sent = header(&format!("{first},{fits}")).expect("members");
        assert_eq!(sent.len(), 8192);
        let over = member('b', 192);
        assert_eq!(header(&format!("{first},{over}")), Some(first));
    }

    #[test]
    fn a_later_member_that_fits_is_kept() {
        let first = member('a', 8000);
        let large = member('b', 300);
        assert_eq!(
            header(&format!("{first},{large},c=1")),
            Some(format!("{first},c=1"))
        );
    }

    #[test]
    fn a_single_member_over_the_size_limit_is_dropped() {
        assert_eq!(header(&member('a', 8193)), None);
        assert_eq!(
            header(&member('a', 8192)).map(|sent| sent.len()),
            Some(8192)
        );
    }

    #[test]
    fn duplicate_keys_are_kept_in_order() {
        let baggage = parse(Some("k=1,j=2,k=3")).expect("members");
        assert_eq!(baggage.as_bytes(), b"k=1,j=2,k=3");
        assert_eq!(baggage.keys().collect::<Vec<_>>(), ["k", "j", "k"]);
    }

    #[test]
    fn text_with_no_usable_member_gives_no_header() {
        assert!(parse(None).is_none());
        for text in ["", " \t ", ",,,", "bad", "a b=1,=,;"] {
            assert!(parse(Some(text)).is_none(), "{text:?}");
        }
    }

    #[test]
    fn no_text_fails_the_parser() {
        let alphabet = ['a', '=', ';', ',', '%', ' ', '\t', '\0', '"', '\u{e9}'];
        for first in alphabet {
            for second in alphabet {
                for third in alphabet {
                    let text: String = [first, second, third].iter().collect();
                    let _parsed = parse(Some(&text));
                }
            }
        }
    }
}

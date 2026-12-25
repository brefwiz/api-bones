// SPDX-License-Identifier: MIT
//! Splitting a protobuf message by field number, without its schema: every
//! field not asked for is carried over byte for byte, in its place.

use buffa::encoding::{Tag, WireType, decode_varint, encode_varint, skip_field, varint_len};
use bytes::Bytes;

/// The bytes are not a protobuf message, or repeat a field past
/// [`MAX_ELEMENTS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Malformed;

/// One field as it stands in the message.
pub(super) struct Field {
    pub(super) number: u32,
    /// Tag, length prefix and value.
    pub(super) whole: Bytes,
    /// Where the tag ends in `whole`.
    tagged: usize,
    value: Bytes,
    wire: WireType,
}

impl Field {
    /// The body of a length-delimited field.
    pub(super) fn delimited(&self) -> Result<Bytes, Malformed> {
        (self.wire == WireType::LengthDelimited)
            .then(|| self.value.clone())
            .ok_or(Malformed)
    }
}

/// The most elements [`repeated`] holds: what the element memory budget of a
/// typed decode allows for a repeated field of byte strings.
pub(super) const MAX_ELEMENTS: usize = buffa::DEFAULT_ELEMENT_MEMORY_LIMIT / size_of::<Bytes>();

/// The field starting at `at`, leaving `at` past it.
fn field(message: &Bytes, at: &mut usize) -> Result<Field, Malformed> {
    let start = *at;
    let mut rest = &message[start..];
    let tag = Tag::decode(&mut rest).map_err(|_| Malformed)?;
    let tagged = message.len() - start - rest.len();
    let wire = tag.wire_type();
    // `skip_field` would take a group.
    if matches!(wire, WireType::StartGroup | WireType::EndGroup) {
        return Err(Malformed);
    }
    let mut value = rest;
    skip_field(tag, &mut rest).map_err(|_| Malformed)?;
    if wire == WireType::LengthDelimited {
        decode_varint(&mut value).map_err(|_| Malformed)?;
    }
    let end = message.len() - rest.len();
    let from = message.len() - value.len();
    *at = end;
    Ok(Field {
        number: tag.field_number(),
        whole: message.slice(start..end),
        tagged,
        value: message.slice(from..end),
        wire,
    })
}

/// The top-level fields of `message`, in order, each read when asked for.
/// Groups are refused; nothing follows a refusal.
pub(super) fn fields(message: &Bytes) -> impl Iterator<Item = Result<Field, Malformed>> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= message.len() {
            return None;
        }
        let read = field(message, &mut at);
        if read.is_err() {
            at = message.len();
        }
        Some(read)
    })
}

/// The bodies of the length-delimited field `number`, in order.
fn bodies(message: &Bytes, number: u32) -> impl Iterator<Item = Result<Bytes, Malformed>> + '_ {
    fields(message).filter_map(move |read| match read {
        Ok(field) => (field.number == number).then(|| field.delimited()),
        Err(refusal) => Some(Err(refusal)),
    })
}

/// Every length-delimited body of field `number`, in order; refused past
/// [`MAX_ELEMENTS`].
pub(super) fn repeated(message: &Bytes, number: u32) -> Result<Vec<Bytes>, Malformed> {
    let mut held = Vec::new();
    for body in bodies(message, number) {
        if held.len() == MAX_ELEMENTS {
            return Err(Malformed);
        }
        held.push(body?);
    }
    Ok(held)
}

/// The last occurrence of the length-delimited field `number`.
pub(super) fn last(message: &Bytes, number: u32) -> Result<Option<Bytes>, Malformed> {
    bodies(message, number).try_fold(None, |_, body| body.map(Some))
}

/// The singular message field `number`: its occurrences merged, which in
/// protobuf is their concatenation.
pub(super) fn merged(message: &Bytes, number: u32) -> Result<Option<Bytes>, Malformed> {
    let mut whole: Option<Vec<u8>> = None;
    for part in bodies(message, number) {
        whole.get_or_insert_with(Vec::new).extend_from_slice(&part?);
    }
    Ok(whole.map(Bytes::from))
}

/// The last occurrence of the varint field `number`.
pub(super) fn number_of(message: &Bytes, number: u32) -> Result<Option<u64>, Malformed> {
    let mut held = None;
    for read in fields(message) {
        let field = read?;
        if field.number == number {
            held = Some(field);
        }
    }
    held.map(|field| {
        if field.wire != WireType::Varint {
            return Err(Malformed);
        }
        decode_varint(&mut &field.value[..]).map_err(|_| Malformed)
    })
    .transpose()
}

/// `message` without any occurrence of the fields in `numbers`.
pub(super) fn without(message: &Bytes, numbers: &[u32]) -> Result<Vec<u8>, Malformed> {
    let mut out = Vec::new();
    for read in fields(message) {
        let field = read?;
        if !numbers.contains(&field.number) {
            out.extend_from_slice(&field.whole);
        }
    }
    Ok(out)
}

/// `message` with each field renumbered by `map`, pairs of the number it has
/// and the number it gets, `0` dropping it; values keep their bytes. `None`
/// when a field is not in the map.
pub(super) fn carried(message: &Bytes, map: &[(u32, u32)]) -> Result<Option<Vec<u8>>, Malformed> {
    let mut out = Vec::new();
    for read in fields(message) {
        let field = read?;
        let Some((_, to)) = map.iter().find(|(from, _)| *from == field.number) else {
            return Ok(None);
        };
        if *to != 0 {
            put_tag(&mut out, *to, field.wire);
            out.extend_from_slice(&field.whole[field.tagged..]);
        }
    }
    Ok(Some(out))
}

/// Not `Tag::encode`: `Tag::new` panics on a number out of range, and numbers
/// come from the caller's shape.
fn put_tag(out: &mut Vec<u8>, number: u32, wire: WireType) {
    encode_varint(u64::from(number) << 3 | wire as u64, out);
}

/// The bytes the tag of field `number` takes.
pub(super) fn tag_len(number: u32) -> usize {
    varint_len(u64::from(number) << 3)
}

pub(super) fn put_delimited(out: &mut Vec<u8>, number: u32, body: &[u8]) {
    put_tag(out, number, WireType::LengthDelimited);
    encode_varint(body.len() as u64, out);
    out.extend_from_slice(body);
}

pub(super) fn put_number(out: &mut Vec<u8>, number: u32, value: u64) {
    put_tag(out, number, WireType::Varint);
    encode_varint(value, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Field 1 a string, 9 a varint, 7 a fixed32, 3 a fixed64.
    fn message() -> Bytes {
        let mut out = Vec::new();
        put_delimited(&mut out, 1, b"a");
        put_number(&mut out, 9, 300);
        out.extend_from_slice(&[0x3d, 1, 2, 3, 4]);
        out.extend_from_slice(&[0x19, 1, 2, 3, 4, 5, 6, 7, 8]);
        put_delimited(&mut out, 1, b"bc");
        out.into()
    }

    #[test]
    fn untouched_fields_keep_their_bytes_and_order() {
        let kept = without(&message(), &[1]).expect("a message");
        assert_eq!(kept, message()[3..message().len() - 4]);
        assert_eq!(without(&message(), &[]).expect("a message"), message());
    }

    #[test]
    fn a_field_is_read_by_its_number() {
        assert_eq!(repeated(&message(), 1).expect("strings"), ["a", "bc"]);
        assert_eq!(last(&message(), 1), Ok(Some(Bytes::from_static(b"bc"))));
        assert_eq!(merged(&message(), 1), Ok(Some(Bytes::from_static(b"abc"))));
        assert_eq!(merged(&message(), 2), Ok(None));
        assert_eq!(number_of(&message(), 9), Ok(Some(300)));
        assert_eq!(number_of(&message(), 1), Err(Malformed));
        assert_eq!(repeated(&message(), 9), Err(Malformed));
    }

    #[test]
    fn a_carried_field_changes_its_number_and_keeps_its_value() {
        let moved = carried(&message(), &[(1, 2), (9, 9), (7, 0), (3, 20)])
            .expect("a message")
            .expect("every field is mapped");
        let moved = Bytes::from(moved);
        assert_eq!(repeated(&moved, 2).expect("strings"), ["a", "bc"]);
        assert_eq!(number_of(&moved, 9), Ok(Some(300)));
        assert!(fields(&moved).all(|read| read.is_ok_and(|f| f.number != 7)));
        assert_eq!(carried(&message(), &[(1, 1)]), Ok(None));
    }

    #[test]
    fn a_field_repeated_past_the_element_budget_is_refused() {
        // Field 1, empty, as many times as asked.
        let of = |count: usize| Bytes::from([0x0a, 0].repeat(count));
        let held = repeated(&of(MAX_ELEMENTS), 1).expect("within the budget");
        assert_eq!(held.len(), MAX_ELEMENTS);
        let past = of(MAX_ELEMENTS + 1);
        assert_eq!(repeated(&past, 1), Err(Malformed));
        assert_eq!(last(&past, 1), Ok(Some(Bytes::new())));
    }

    #[test]
    fn what_is_not_a_message_is_refused() {
        for bytes in [&[0x0a, 5, 1][..], &[0x0b], &[0x00, 0], &[0x08], &[0x09, 1]] {
            let message = Bytes::copy_from_slice(bytes);
            assert!(fields(&message).any(|read| read.is_err()), "{bytes:?}");
        }
        assert!(decode_varint(&mut &[0xff; 11][..]).is_err());
    }

    #[test]
    fn a_group_field_is_refused() {
        // Field 1 as a whole group: start, then end.
        let group = Bytes::from_static(&[0x0b, 0x0c]);
        assert_eq!(without(&group, &[]), Err(Malformed));
    }

    #[test]
    fn a_truncated_length_is_refused() {
        // Field 1, a length prefix that never ends.
        let cut = Bytes::from_static(&[0x0a, 0x80]);
        assert_eq!(repeated(&cut, 1), Err(Malformed));
    }
}

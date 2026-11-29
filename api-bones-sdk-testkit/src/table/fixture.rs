// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The fixture op vocabulary: the JSON the rows send verbatim to the fixture's
//! `POST /op`. One constructor per shape, so the shapes live in one place.
//!
//! Every shape is `{"op": "<name>", ..fields}`; the names and fields are those
//! of the fixture crate's `Op`. The fixture answers `{ok: true}` or
//! `{ok: false, text}`; an observation is judged inside the fixture, which is
//! the independent witness of what the SDK sent.
//!
//! The rows add one op to the fixture's own: `forget`, which drops every
//! request seen so far and starts a fresh revision window, so a walk that only
//! filled the revision cache is not counted as the call under test.

use serde_json::{Value, json};

use crate::program::Op;

/// A fixture op named `name` with the fields of `fields`.
///
/// # Panics
/// When `fields` is not a JSON object: a defect of the caller.
#[must_use]
pub fn op(name: &str, fields: Value) -> Op {
    let Value::Object(mut map) = fields else {
        panic!("the fields of a fixture op are an object");
    };
    map.insert("op".to_owned(), Value::String(name.to_owned()));
    Op::Fixture {
        json: Value::Object(map),
    }
}

/// A fixture op that takes no field.
#[must_use]
pub fn bare(name: &str) -> Op {
    op(name, json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixture_op_names_itself_beside_its_fields() {
        let Op::Fixture { json } = op("page_delay", json!({"ms": 5})) else {
            panic!("a fixture op");
        };
        assert_eq!(json, json!({"op": "page_delay", "ms": 5}));
    }

    #[test]
    #[should_panic(expected = "an object")]
    fn fields_that_are_not_an_object_are_refused() {
        let _ = op("x", json!(1));
    }
}

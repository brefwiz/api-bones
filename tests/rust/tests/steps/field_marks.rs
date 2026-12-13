// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Reads a boolean field option back from a compiled contract.

use std::collections::BTreeMap;

use prost_reflect::DescriptorPool;

/// A contract declaring `fields` as the body of the one message
/// [`read_marks`] reads.
#[must_use]
pub fn message_contract(fields: &str) -> String {
    format!(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         import \"bones/v1/annotations.proto\";\n\
         message Answer {{\n{fields}}}\n"
    )
}

/// Returns, per field name of the message in `pool`, whether the field option
/// `option` is set to true.
///
/// # Panics
/// When `pool` declares no `option` or was not compiled from
/// [`message_contract`].
pub fn read_marks(pool: &DescriptorPool, option: &str) -> BTreeMap<String, bool> {
    let extension = pool
        .get_extension_by_name(option)
        .unwrap_or_else(|| panic!("no extension {option}"));
    let answer = pool
        .get_message_by_name("contract.v1.Answer")
        .expect("answer");
    answer
        .fields()
        .map(|field| {
            let options = field.options();
            let marked = options.has_extension(&extension)
                && options.get_extension(&extension).as_bool() == Some(true);
            (field.name().to_owned(), marked)
        })
        .collect()
}

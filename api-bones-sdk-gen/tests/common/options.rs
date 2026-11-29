// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Edits of a copy of the test service's contract protos, shared by the
//! wrapper generator's Kotlin test and the internal BDD lane; nothing here
//! reads the including crate's manifest directory or binaries.

use std::fs;
use std::path::Path;

/// A copy of the directory `from` at `to`, with its subdirectories.
pub fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a directory");
    for entry in fs::read_dir(from).expect("a directory") {
        let path = entry.expect("an entry").path();
        let target = to.join(path.file_name().expect("a name"));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            fs::copy(&path, &target).expect("a copy");
        }
    }
}

/// Adds the optional string `field` to the `NumbersOptions` message of the
/// test service's contract copied under `contract`.
pub fn add_option_field(contract: &Path, field: &str) {
    let numbers = contract.join("contract/sdk/v1/numbers.proto");
    let text = fs::read_to_string(&numbers).expect("the numbers proto");
    let altered = text.replace(
        "optional uint32 default_page_size = 1;",
        &format!("optional uint32 default_page_size = 1;\n  optional string {field} = 2;"),
    );
    assert_ne!(text, altered, "the options message was not found");
    fs::write(&numbers, altered).expect("an altered proto");
}

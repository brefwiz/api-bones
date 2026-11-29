// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `tests kotlin` over a one-feature project: every generated file, and the
//! census manifest, is the committed snapshot under `fixtures/tests-kotlin/expected`.
//! `SDK_GEN_UPDATE_FIXTURES=1` rewrites the snapshot instead of comparing.

use std::path::Path;

use crate::common::tests_project::Target;

const TARGET: Target = Target {
    command: "kotlin",
    language: "kotlin",
};

#[test]
fn the_generated_suite_is_the_snapshot() {
    TARGET.assert_snapshot();
}

#[test]
fn the_suite_names_no_member_the_members_file_lacks() {
    let found = TARGET.generate("members");
    let test = &found[Path::new("generated/FTest.kt")];
    assert!(test.contains("class FTest"));
    assert!(
        test.contains("taken { runBlocking { r_"),
        "the unary idiom wraps the call"
    );
    assert!(
        !test.contains("<suspend call>"),
        "every hole of an idiom row is filled"
    );
    assert!(test.contains("getWidget"));
    assert!(
        !test.contains("page.items"),
        "an owed row is never rendered"
    );
}

#[test]
fn every_canary_of_the_contract_goes_through_the_kits_canary() {
    let found = TARGET.generate_contract();
    let test = &found[Path::new("generated/CanaryTest.kt")];
    assert_eq!(
        test.matches("canary(OpRef(").count(),
        api_bones_sdk_testkit::canary::ALL.len()
    );
}

#[test]
fn the_generation_is_deterministic() {
    TARGET.assert_deterministic();
}

#[test]
fn the_header_carries_the_license_of_the_owning_package() {
    TARGET.assert_header_follows_the_package_license();
}

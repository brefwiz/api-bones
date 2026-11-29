// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! One test per form of expectation and lane: the canary of the form must go
//! red at its wrong expectation, by assertion. A lane whose canary passes, or
//! goes red by a crash or a timeout, has an assertion that proves nothing.

use api_bones_sdk_call_contract_rust::{Kind, canary_goes_red};
use api_bones_sdk_testkit::canary::{ALL, Form};

macro_rules! canaries {
    ($($name:ident => $form:ident),+ $(,)?) => {
        $(
            mod $name {
                use super::*;

                #[test]
                fn direct() {
                    assert!(canary_goes_red(Kind::Direct, Form::$form));
                }

                #[test]
                fn ffi() {
                    assert!(canary_goes_red(Kind::Ffi, Form::$form));
                }
            }
        )+

        const TESTED: &[Form] = &[$(Form::$form),+];
    };
}

canaries!(
    value => Value,
    values => Values,
    static_answer => Static,
    pages => Pages,
    items => Items,
    page => Page,
    from_cache => FromCache,
    over => Over,
    ticks => Ticks,
    batch => Batch,
    error => Error,
    no_error => NoError,
    span => Span,
    host => Host,
    tracer => Tracer,
    cache => Cache,
    surface => Surface,
);

#[test]
fn every_form_has_its_tests() {
    assert_eq!(TESTED, ALL);
}

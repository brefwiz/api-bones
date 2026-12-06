// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! One test per form of expectation and lane: the canary of the form must go
//! red at its wrong expectation, by assertion. A lane whose canary passes, or
//! goes red by a crash or a timeout, has an assertion that proves nothing.

use api_bones_sdk_call_contract_rust::{Kind, canary_goes_red};
use api_bones_sdk_testkit::canary::{ALL, Form};

macro_rules! canaries {
    ($kind:expr) => {
        canaries!(
            $kind;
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
            spans_omit => SpansOmit,
            cache => Cache,
            surface => Surface,
        );
    };
    ($kind:expr; $($name:ident => $form:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                assert!(canary_goes_red($kind, Form::$form));
            }
        )+

        pub(super) const TESTED: &[Form] = &[$(Form::$form),+];
    };
}

mod direct {
    use super::*;

    canaries!(Kind::Direct);
}

mod ffi {
    use super::*;

    canaries!(Kind::Ffi);
}

#[test]
fn every_form_has_its_tests() {
    assert_eq!(direct::TESTED, ALL);
    assert_eq!(ffi::TESTED, ALL);
}

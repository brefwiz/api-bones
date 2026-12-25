// SPDX-License-Identifier: MIT
//! The Layer 2 of the api-bones library functions. Every export answers from
//! the Rust core, so each language reaches one implementation through its
//! binding.

use api_bones_sdk_macros::{client, error, l2};

l2! { error_catalogs = &[] }

/// Raw calls. Under `wasm` the artifact exports them as `RawClient`.
pub use api_bones_sdk::call::raw;

#[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
uniffi::setup_scaffolding!("api_bones_connect_l2");
// The Kotlin and Swift code `l2!` and `#[client]` generate names this crate.
#[cfg(all(feature = "uniffi", not(target_arch = "wasm32")))]
use api_bones_sdk_ffi as _;

/// Layer 1: generated at build time from the shipped protos.
#[expect(
    clippy::cast_lossless,
    clippy::elidable_lifetime_names,
    clippy::missing_fields_in_debug,
    clippy::pub_underscore_fields,
    clippy::default_trait_access,
    clippy::match_same_arms,
    clippy::redundant_closure_for_method_calls,
    clippy::semicolon_if_nothing_returned,
    clippy::single_match_else,
    clippy::too_many_lines,
    clippy::unreadable_literal,
    clippy::wrong_self_convention,
    reason = "connectrpc and buffa generate this module; a fix here dies at the next codegen run"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/_connectrpc.rs"));
}

/// The well-known types, under the `generated::<package>::<Message>` path an
/// `#[export(args = ...)]` reads its proto message name from.
mod well_known {
    pub mod generated {
        pub use buffa_types::google;
    }
}

/// The same message as the type another crate generated from the same proto.
fn recode<T: buffa::Message, U: buffa::Message>(message: &T) -> U {
    U::decode_from_slice(&message.encode_to_vec())
        .expect("both types are generated from one proto message")
}

/// `call` as the SDK core reads it: the details it bounds or refuses are gone.
fn read_by_core(
    call: &generated::bones::sdk::v1::CallError,
) -> generated::bones::sdk::v1::CallError {
    use api_bones_sdk::__private::{decode_call_error, encode_call_error};
    use buffa::Message as _;

    let error = decode_call_error(&call.encode_to_vec()).expect("an encoded CallError decodes");
    generated::bones::sdk::v1::CallError::decode_from_slice(&encode_call_error(&error))
        .expect("the core encodes a CallError")
}

/// The wire form of a field violation.
fn failure(violation: api_bones_fields::FieldViolation) -> generated::bones::v1::ValidationFailure {
    recode(&api_bones_fields::ValidationFailure::from(violation))
}

/// Reading what a refusal carried.
#[client(surface = "connect-error-info", proto = crate::generated::bones::sdk::v1)]
pub mod refusals {
    /// The first `ErrorInfo` of a refusal.
    #[export(sync, args = crate::generated::bones::sdk::v1::CallError)]
    #[must_use]
    pub fn error_info_of(
        call: &crate::generated::bones::sdk::v1::CallError,
    ) -> crate::generated::bones::sdk::v1::ErrorInfoOf {
        crate::generated::bones::sdk::v1::ErrorInfoOf {
            info: crate::read_by_core(call).infos.into_iter().next().into(),
            ..Default::default()
        }
    }

    /// Every `ErrorInfo` of a refusal, in detail order.
    #[export(sync, args = crate::generated::bones::sdk::v1::CallError)]
    #[must_use]
    pub fn error_infos_of(
        call: &crate::generated::bones::sdk::v1::CallError,
    ) -> crate::generated::bones::sdk::v1::ErrorInfos {
        crate::generated::bones::sdk::v1::ErrorInfos {
            infos: crate::read_by_core(call).infos,
            ..Default::default()
        }
    }

    /// The field violations of a refusal.
    #[export(sync, args = crate::generated::bones::sdk::v1::CallError)]
    #[must_use]
    pub fn violations_of(
        call: &crate::generated::bones::sdk::v1::CallError,
    ) -> crate::generated::bones::sdk::v1::Violations {
        crate::generated::bones::sdk::v1::Violations {
            violations: crate::read_by_core(call).violations,
            ..Default::default()
        }
    }
}

/// The wait a refusal named.
#[client(surface = "connect-retry-after", proto = crate::generated::bones::sdk::v1)]
pub mod retry {
    /// How long the refusal asked the caller to wait.
    #[export(sync, args = crate::generated::bones::sdk::v1::CallError)]
    #[must_use]
    pub fn retry_after_of(
        call: &crate::generated::bones::sdk::v1::CallError,
    ) -> crate::generated::bones::sdk::v1::RetryAfter {
        crate::generated::bones::sdk::v1::RetryAfter {
            wait: crate::read_by_core(call).retry_after,
            ..Default::default()
        }
    }
}

/// The caller's half of an anonymous public write, for a host that does the
/// HTTP itself.
#[client(surface = "connect-public-write", proto = crate::generated::bones::sdk::v1)]
pub mod public_write {
    use api_bones::connect::public_write as core;

    /// A new idempotency key. One per submission, kept across retries.
    ///
    /// # Errors
    /// `NO_RANDOM_SOURCE` when the host has no secure random source.
    #[export(sync)]
    pub fn public_write_key() -> Result<String, api_bones_sdk::Error> {
        core::new_idempotency_key().map_err(|_| crate::PublicWriteError::NoRandomSource.into())
    }

    /// The `public-write-proof` header of one submission.
    #[export(sync, args = crate::generated::bones::sdk::v1::PublicWriteProofInput)]
    #[must_use]
    pub fn public_write_proof(
        input: &crate::generated::bones::sdk::v1::PublicWriteProofInput,
    ) -> crate::generated::bones::sdk::v1::PublicWriteProof {
        let submission = core::Submission {
            rpc: &input.rpc,
            organization: &input.organization,
            idempotency_key: &input.idempotency_key,
        };
        let now = match input.now_unix {
            0 => core::now_unix(),
            at => at,
        };
        crate::generated::bones::sdk::v1::PublicWriteProof {
            header: core::solve(submission, input.difficulty_bits, now).unwrap_or_default(),
            ..Default::default()
        }
    }

    /// The methods a generated method policy document declares as public
    /// writes, with their defaults and the difficulty cap applied. A document
    /// with any declaration that cannot be trusted grants none.
    ///
    /// # Errors
    /// `UNSUPPORTED_POLICY_SCHEMA` when the document's `schemaVersion` is
    /// missing or unknown.
    #[export(sync, args = crate::well_known::generated::google::protobuf::StringValue)]
    pub fn public_write_policy(
        document: &crate::well_known::generated::google::protobuf::StringValue,
    ) -> Result<crate::generated::bones::sdk::v1::PublicWritePolicyIndex, api_bones_sdk::Error>
    {
        let index = core::index_public_write_policy(&document.value)
            .map_err(|_| crate::PublicWriteError::UnsupportedPolicySchema)?;
        Ok(crate::generated::bones::sdk::v1::PublicWritePolicyIndex {
            methods: index
                .into_iter()
                .map(|(rpc, policy)| {
                    let method = crate::generated::bones::sdk::v1::PublicWriteMethod {
                        organization_json_name: policy.organization_json_name().to_owned(),
                        idempotency_key_json_name: policy
                            .idempotency_key_json_name()
                            .unwrap_or_default()
                            .to_owned(),
                        difficulty_bits: policy.difficulty_bits(),
                        ..Default::default()
                    };
                    (rpc, method)
                })
                .collect(),
            ..Default::default()
        })
    }

    /// Whether a refusal's detail is the lane asking for a proof.
    #[export(sync, args = crate::generated::bones::sdk::v1::PublicWriteRefusalDetail)]
    #[must_use]
    pub fn public_write_proof_demand(
        detail: &crate::generated::bones::sdk::v1::PublicWriteRefusalDetail,
    ) -> crate::generated::bones::sdk::v1::PublicWriteProofDemand {
        let demand = (detail.connect_code == "failed_precondition"
            && detail.r#type == core::PROOF_DETAIL_TYPE)
            .then(|| core::proof_demand_of_detail(&detail.value))
            .flatten();
        demand.map_or_else(Default::default, |demand| {
            crate::generated::bones::sdk::v1::PublicWriteProofDemand {
                required: true,
                difficulty_bits: demand.difficulty_bits,
                server_time_unix: demand.server_time_unix,
                ..Default::default()
            }
        })
    }
}

/// The platform locales and the matching of language tags.
#[client(surface = "error-localization", proto = crate::generated::bones::sdk::v1)]
pub mod locales {
    fn list(tags: &[&str]) -> crate::generated::bones::sdk::v1::LocaleList {
        crate::generated::bones::sdk::v1::LocaleList {
            locales: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            ..Default::default()
        }
    }

    /// The locales the platform words its messages in.
    #[export(sync)]
    #[must_use]
    pub fn platform_locales() -> crate::generated::bones::sdk::v1::LocaleList {
        list(&api_bones_i18n::PLATFORM_LOCALES)
    }

    /// The locales a user interface offers.
    #[export(sync)]
    #[must_use]
    pub fn ui_locales() -> crate::generated::bones::sdk::v1::LocaleList {
        list(&api_bones_i18n::UI_LOCALES)
    }

    /// The locales a user interface offers beyond the platform's.
    #[export(sync)]
    #[must_use]
    pub fn kept_locales() -> crate::generated::bones::sdk::v1::LocaleList {
        list(&api_bones_i18n::KEPT_LOCALES)
    }

    /// The platform locale each alias tag stands for.
    #[export(sync)]
    #[must_use]
    pub fn locale_aliases() -> crate::generated::bones::sdk::v1::LocaleAliases {
        crate::generated::bones::sdk::v1::LocaleAliases {
            aliases: api_bones_i18n::ALIASES
                .iter()
                .map(|(alias, locale)| ((*alias).to_owned(), (*locale).to_owned()))
                .collect(),
            ..Default::default()
        }
    }

    /// The formatting locales of the locales that borrow them.
    #[export(sync)]
    #[must_use]
    pub fn format_locales() -> crate::generated::bones::sdk::v1::FormatLocales {
        crate::generated::bones::sdk::v1::FormatLocales {
            locales: api_bones_i18n::FORMAT_LOCALES
                .iter()
                .map(|(locale, format, plural)| {
                    let formats = crate::generated::bones::sdk::v1::FormatLocale {
                        format: (*format).to_owned(),
                        plural: (*plural).to_owned(),
                        ..Default::default()
                    };
                    ((*locale).to_owned(), formats)
                })
                .collect(),
            ..Default::default()
        }
    }

    /// The locale used when a request matches none.
    #[export(sync)]
    #[must_use]
    pub fn default_locale() -> String {
        api_bones_i18n::DEFAULT_LOCALE.to_owned()
    }

    /// The platform locale `tag` matches.
    #[export(sync)]
    #[must_use]
    pub fn match_locale(tag: &str) -> crate::generated::bones::sdk::v1::LocaleMatch {
        crate::generated::bones::sdk::v1::LocaleMatch {
            locale: api_bones_i18n::match_locale(tag).map(str::to_owned),
            ..Default::default()
        }
    }

    /// The platform locale that answers `requested`.
    #[export(sync)]
    #[must_use]
    pub fn negotiate_locale(requested: &str) -> String {
        api_bones_i18n::negotiate_locale(requested).to_owned()
    }

    /// The canonical BCP 47 form of a language tag.
    ///
    /// # Errors
    /// `INVALID_LANGUAGE_TAG` when `raw` is not a language tag.
    #[export(sync)]
    pub fn canonical_tag(raw: &str) -> Result<String, api_bones_sdk::Error> {
        api_bones_i18n::canonical_tag(raw)
            .map_err(|_| crate::LocaleError::InvalidLanguageTag.into())
    }

    /// Which of the `available` content locales to show.
    #[export(sync)]
    #[must_use]
    pub fn pick_content_locale(
        accept_language: &str,
        available: &crate::generated::bones::sdk::v1::LocaleList,
        primary: &str,
    ) -> String {
        api_bones_i18n::pick_content_locale(accept_language, &available.locales, primary)
    }
}

/// The refusals of the locale functions.
#[error(emitter = "bones")]
#[derive(Debug)]
enum LocaleError {
    #[error(code = "INVALID_LANGUAGE_TAG", platform = "BAD_REQUEST")]
    InvalidLanguageTag,
}

/// The refusals of the public write functions.
#[error(emitter = "bones")]
#[derive(Debug)]
enum PublicWriteError {
    #[error(code = "NO_RANDOM_SOURCE", platform = "INTERNAL_SERVER_ERROR")]
    NoRandomSource,
    #[error(code = "UNSUPPORTED_POLICY_SCHEMA", platform = "BAD_REQUEST")]
    UnsupportedPolicySchema,
}

/// Validation of typed field definitions and values.
#[client(surface = "typed-fields", proto = crate::generated::bones::sdk::v1)]
pub mod fields {
    use crate::generated::bones::sdk::v1::DefinitionChange as Wire;
    use api_bones_fields::DefinitionChange as Change;

    /// What is wrong with `definition`; empty when it is valid.
    #[export(sync, args = crate::generated::bones::v1::FieldDefinition)]
    #[must_use]
    pub fn validate_definition(
        definition: &crate::generated::bones::v1::FieldDefinition,
    ) -> crate::generated::bones::sdk::v1::Violations {
        let violations = api_bones_fields::validate_definition(&crate::recode(definition))
            .err()
            .unwrap_or_default();
        crate::generated::bones::sdk::v1::Violations {
            violations: violations.into_iter().map(crate::failure).collect(),
            ..Default::default()
        }
    }

    /// Why `value` does not satisfy `definition`, when it does not.
    #[export(sync)]
    #[must_use]
    pub fn validate_value(
        definition: &crate::generated::bones::v1::FieldDefinition,
        value: &crate::generated::bones::v1::TypedValue,
    ) -> crate::generated::bones::sdk::v1::ViolationOf {
        let violation =
            api_bones_fields::validate_value(&crate::recode(definition), &crate::recode(value))
                .err();
        crate::generated::bones::sdk::v1::ViolationOf {
            violation: violation.map(crate::failure).into(),
            ..Default::default()
        }
    }

    /// How `next` differs from the definition `old` it replaces.
    #[export(sync)]
    #[must_use]
    pub fn validate_definition_change(
        old: &crate::generated::bones::v1::FieldDefinition,
        next: &crate::generated::bones::v1::FieldDefinition,
    ) -> crate::generated::bones::sdk::v1::DefinitionChangeResult {
        let (change, violations) = match api_bones_fields::validate_definition_change(
            &crate::recode(old),
            &crate::recode(next),
        ) {
            Ok(Change::Unchanged) => (Wire::DEFINITION_CHANGE_UNCHANGED, Vec::new()),
            Ok(Change::Compatible) => (Wire::DEFINITION_CHANGE_COMPATIBLE, Vec::new()),
            Ok(Change::Narrowing) => (Wire::DEFINITION_CHANGE_NARROWING, Vec::new()),
            Err(violations) => (Wire::DEFINITION_CHANGE_UNSPECIFIED, violations),
        };
        crate::generated::bones::sdk::v1::DefinitionChangeResult {
            change: change.into(),
            violations: violations.into_iter().map(crate::failure).collect(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests;

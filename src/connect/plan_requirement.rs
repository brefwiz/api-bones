// SPDX-License-Identifier: MIT
//! "The organization's plan lacks this", carried across a Connect call.
//!
//! A product action a person cannot use because the plan does not include it,
//! or because a limit is reached, is refused with a `bones.v1.PlanRequirement`
//! detail beside the `ErrorInfo` whose code stays the error's identity. A client
//! reads it with [`plan_requirement_of`] and leads the person to the plans of
//! the product. It is never retried.
//!
//! Only a signed-in member of the organization whose plan is short receives it:
//! an emitter refuses an anonymous visitor or another organization's guest
//! without it. The values arrive from the remote peer and reach a link, so a
//! detail whose product code or item breaks the grammar is treated as absent,
//! and at most [`MAX_PLAN_REQUIREMENTS`] details of an error are examined.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use connectrpc::{ConnectError, ErrorCode, ErrorDetail};

use super::error_info::{ErrorInfo, Wire, put_len, put_varint, try_with_error_info, wire_fields};
use crate::error::ErrorArgError;

/// The fully-qualified protobuf name of the detail message.
pub const PLAN_REQUIREMENT_TYPE: &str = "bones.v1.PlanRequirement";

/// The most `PlanRequirement` details of one error that are examined.
pub const MAX_PLAN_REQUIREMENTS: usize = 4;

const TYPE_URL_PREFIX: &str = "type.googleapis.com/";
const MAX_NAME_LEN: usize = 128;

/// How the organization's plan is short of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRequirementKind {
    /// The plan does not include the item.
    NotIncluded,
    /// The plan includes the item and all it allows is used.
    LimitReached,
}

/// The wire shape of `bones.v1.PlanRequirement`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRequirement {
    /// The product as it is sold.
    pub product_code: String,
    /// The product's own key for what is short.
    pub item: String,
    /// Whether the item is not included or its limit is reached.
    pub kind: PlanRequirementKind,
    /// For a reached limit, how much of the item is used.
    pub used: Option<u64>,
    /// For a reached limit, how much of the item the plan allows.
    pub allowed: Option<u64>,
}

impl PlanRequirement {
    /// The plan does not include `item` of `product_code`.
    #[must_use]
    pub fn not_included(product_code: impl Into<String>, item: impl Into<String>) -> Self {
        Self {
            product_code: product_code.into(),
            item: item.into(),
            kind: PlanRequirementKind::NotIncluded,
            used: None,
            allowed: None,
        }
    }

    /// `used` of the `allowed` amount of `item` of `product_code` leaves none.
    #[must_use]
    pub fn limit_reached(
        product_code: impl Into<String>,
        item: impl Into<String>,
        used: u64,
        allowed: u64,
    ) -> Self {
        Self {
            product_code: product_code.into(),
            item: item.into(),
            kind: PlanRequirementKind::LimitReached,
            used: Some(used),
            allowed: Some(allowed),
        }
    }

    /// The Connect code of a refusal for this requirement:
    /// `failed_precondition` when not included, `resource_exhausted` when a
    /// limit is reached.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        match self.kind {
            PlanRequirementKind::NotIncluded => ErrorCode::FailedPrecondition,
            PlanRequirementKind::LimitReached => ErrorCode::ResourceExhausted,
        }
    }

    /// The refusal for this requirement: the code of [`Self::code`], `info` as
    /// the error's identity and this message beside it.
    ///
    /// # Errors
    ///
    /// [`ErrorArgError`] when the arguments of `info` break the bounds.
    pub fn refusal(
        &self,
        message: impl Into<String>,
        info: &ErrorInfo,
    ) -> Result<ConnectError, ErrorArgError> {
        let err = try_with_error_info(ConnectError::new(self.code(), message.into()), info)?;
        Ok(err.with_detail(self.to_detail()))
    }

    /// Whether the product code and the item match their grammar.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        valid_name(&self.product_code, b"-") && valid_name(&self.item, b"._-")
    }

    /// Protobuf wire bytes. An amount that is set is written even when zero.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (field, value) in [(1, &self.product_code), (2, &self.item)] {
            if !value.is_empty() {
                put_len(&mut out, field, value.as_bytes());
            }
        }
        out.push(3 << 3);
        put_varint(
            &mut out,
            match self.kind {
                PlanRequirementKind::NotIncluded => 1,
                PlanRequirementKind::LimitReached => 2,
            },
        );
        for (field, value) in [(4_u8, self.used), (5, self.allowed)] {
            if let Some(value) = value {
                out.push(field << 3);
                put_varint(&mut out, value);
            }
        }
        out
    }

    /// Decode protobuf wire bytes. Unknown fields are skipped; malformed input,
    /// or a kind this reader does not know, yields `None`. The amounts of a
    /// requirement that is not a reached limit are dropped.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut requirement = Self::not_included("", "");
        let mut kind = 0;
        for (field, value) in wire_fields(bytes)? {
            match (field, value) {
                (1, Wire::Len(payload)) => {
                    std::str::from_utf8(payload)
                        .ok()?
                        .clone_into(&mut requirement.product_code);
                }
                (2, Wire::Len(payload)) => {
                    std::str::from_utf8(payload)
                        .ok()?
                        .clone_into(&mut requirement.item);
                }
                (3, Wire::Varint(value)) => kind = value,
                (4, Wire::Varint(value)) => requirement.used = Some(value),
                (5, Wire::Varint(value)) => requirement.allowed = Some(value),
                _ => {}
            }
        }
        match kind {
            1 => {
                requirement.used = None;
                requirement.allowed = None;
            }
            2 => requirement.kind = PlanRequirementKind::LimitReached,
            _ => return None,
        }
        Some(requirement)
    }

    /// The Connect error detail carrying this message.
    #[must_use]
    pub fn to_detail(&self) -> ErrorDetail {
        ErrorDetail {
            type_url: PLAN_REQUIREMENT_TYPE.to_owned(),
            value: Some(STANDARD_NO_PAD.encode(self.encode())),
            debug: None,
        }
    }
}

fn is_plan_requirement(detail: &ErrorDetail) -> bool {
    detail
        .type_url
        .strip_prefix(TYPE_URL_PREFIX)
        .unwrap_or(&detail.type_url)
        == PLAN_REQUIREMENT_TYPE
}

/// Whether a Connect error carries a `bones.v1.PlanRequirement` detail,
/// readable or not. Such a refusal is never replayed.
#[must_use]
pub fn carries_plan_requirement(err: &ConnectError) -> bool {
    err.details.iter().any(is_plan_requirement)
}

/// The first well-formed `bones.v1.PlanRequirement` detail of a Connect error.
#[must_use]
pub fn plan_requirement_of(err: &ConnectError) -> Option<PlanRequirement> {
    err.details
        .iter()
        .filter(|detail| is_plan_requirement(detail))
        .take(MAX_PLAN_REQUIREMENTS)
        .filter_map(|detail| {
            let encoded = detail.value.as_deref()?;
            let bytes = STANDARD_NO_PAD
                .decode(encoded)
                .or_else(|_| STANDARD.decode(encoded))
                .ok()?;
            PlanRequirement::decode(&bytes)
        })
        .find(PlanRequirement::is_well_formed)
}

/// A lower-case letter or digit, then letters, digits and `punctuation`.
fn valid_name(name: &str, punctuation: &[u8]) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    name.len() <= MAX_NAME_LEN
        && name.bytes().next().is_some_and(plain)
        && name.bytes().all(|b| plain(b) || punctuation.contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{error_info, retry_eligibility::throttle_wait};

    fn limit() -> PlanRequirement {
        PlanRequirement::limit_reached("scheduling", "custom_domain", 0, 0)
    }

    fn with_value(value: String) -> ConnectError {
        ConnectError::new(ErrorCode::ResourceExhausted, "x").with_detail(ErrorDetail {
            type_url: PLAN_REQUIREMENT_TYPE.into(),
            value: Some(value),
            debug: None,
        })
    }

    #[test]
    fn zero_amounts_stay_present_on_the_wire() {
        assert_eq!(PlanRequirement::decode(&limit().encode()), Some(limit()));
    }

    #[test]
    fn a_refusal_carries_the_code_of_its_kind_and_both_details() {
        let info = ErrorInfo::from_code("PLAN_LIMIT_REACHED");
        for (requirement, code) in [
            (limit(), ErrorCode::ResourceExhausted),
            (
                PlanRequirement::not_included("scheduling", "custom_domain"),
                ErrorCode::FailedPrecondition,
            ),
        ] {
            let err = requirement.refusal("no", &info).expect("in bounds");
            assert_eq!(err.code, code);
            assert_eq!(error_info(&err), Some(info.clone()));
            assert_eq!(plan_requirement_of(&err), Some(requirement));
        }
    }

    #[test]
    fn a_detail_that_breaks_the_grammar_or_the_wire_is_absent() {
        for bad in [
            PlanRequirement::not_included("", "seats"),
            PlanRequirement::not_included("Scheduling", "seats"),
            PlanRequirement::not_included("a/b", "seats"),
            PlanRequirement::not_included("scheduling", "-seats"),
            PlanRequirement::not_included("scheduling", "a".repeat(129)),
        ] {
            let err =
                ConnectError::new(ErrorCode::FailedPrecondition, "x").with_detail(bad.to_detail());
            assert_eq!(plan_requirement_of(&err), None, "{bad:?}");
        }
        assert_eq!(plan_requirement_of(&with_value("!!!".into())), None);
        assert_eq!(PlanRequirement::decode(&[0x18, 0x07]), None, "unknown kind");
        assert_eq!(PlanRequirement::decode(&[0x0a, 0x05]), None, "short");
    }

    #[test]
    fn amounts_of_a_missing_item_are_dropped() {
        let sent = PlanRequirement {
            kind: PlanRequirementKind::NotIncluded,
            ..PlanRequirement::limit_reached("scheduling", "seats", 1, 2)
        };
        assert_eq!(
            PlanRequirement::decode(&sent.encode()),
            Some(PlanRequirement::not_included("scheduling", "seats"))
        );
    }

    #[test]
    fn a_plan_refusal_names_no_throttle_wait() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::RETRY_AFTER,
            http::HeaderValue::from_static("1"),
        );
        let throttled = ConnectError::new(ErrorCode::ResourceExhausted, "x").with_headers(headers);
        assert!(throttle_wait(&throttled).is_some());
        assert_eq!(
            throttle_wait(&throttled.with_detail(limit().to_detail())),
            None
        );
    }
}

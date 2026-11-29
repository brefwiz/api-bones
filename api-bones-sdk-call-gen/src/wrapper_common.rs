// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The contract helpers of the unit tests: the descriptor-set fixtures the
//! published generator's own tests build, included from its source so that the
//! two share one definition.

pub(crate) use api_bones_sdk_gen::wrapper_common::Contract;

#[path = "../../api-bones-sdk-gen/src/wrapper_common_fixtures.rs"]
pub(crate) mod testkit;

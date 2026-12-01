// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
#![cfg(feature = "runtime")]
//! The one test binary of the interpreter: the committed goldens replayed
//! through both backends, and the hand-built programs the goldens do not
//! reach, over one harness.

mod common;
mod goldens;
mod programs;

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The one test binary of the generators: `lane kotlin`, `lane typescript` and `tests <language>`
//! against the test service, each module holding one generator's goldens.

mod common;
mod lane_kotlin;
mod lane_typescript;
mod tests_kotlin;
mod tests_ts;

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The command that runs `api-bones-sdk-gen`.

use std::process::Command;

/// The generator's command line up to its arguments. `SDK_GEN_BIN` names a
/// built generator to run directly, which is how a lane that holds the
/// prebuilt binary avoids compiling; unset, cargo builds and runs the same
/// package from the checkout.
pub fn generator_command() -> Command {
    match std::env::var_os("SDK_GEN_BIN") {
        Some(binary) => Command::new(binary),
        None => {
            let mut command = Command::new(env!("CARGO"));
            command.args(["run", "--locked", "-q", "-p", "api-bones-sdk-gen", "--"]);
            command
        }
    }
}

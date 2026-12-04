// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The generators of the sdk-call test surface.

mod lane_common;
mod lane_guard;
mod lane_kotlin;
mod lane_typescript;
#[path = "tests/mod.rs"]
mod native_tests;
#[cfg(test)]
mod wrapper_common;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "api-bones-sdk-call-gen",
    version,
    about = "Generate the sdk-call native test suites and the Kotlin and TypeScript test lanes"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The dispatch file of a test lane that drives a wrapper package
    Lane {
        #[command(subcommand)]
        command: Lane,
    },
    /// Write, or check, the native test suite of one language
    Tests(native_tests::TestsArgs),
}

#[derive(Subcommand)]
enum Lane {
    /// Write `LaneDispatch.kt`, the Kotlin program that runs the commands of
    /// the lane harness against the Kotlin wrapper
    Kotlin(lane_kotlin::LaneKotlinArgs),
    /// Write `LaneDispatch.ts`, the Node program that runs the commands of
    /// the lane harness against the TypeScript wrapper
    Typescript(lane_typescript::LaneTypescriptArgs),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Cmd::Tests(args) => native_tests::run(&args),
        Cmd::Lane {
            command: Lane::Kotlin(args),
        } => lane_kotlin::run(&args),
        Cmd::Lane {
            command: Lane::Typescript(args),
        } => lane_typescript::run(&args),
    }
}

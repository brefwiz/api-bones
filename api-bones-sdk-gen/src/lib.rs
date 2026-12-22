// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The generators of `api-bones-sdk-gen`: the Layer 2 feature gate, the
//! wrapper packages and the model reading they share. The binary is the CLI
//! over them; `api-bones-sdk-call-gen` builds its test generators on the
//! modules exported here.

mod build_ts;
pub mod features;
mod macros_version;
mod option_guard;
mod size;
pub mod wrapper_common;
mod wrapper_errors;
mod wrapper_files;
pub mod wrapper_kotlin;
mod wrapper_package;
mod wrapper_redaction;
mod wrapper_swift;
pub mod wrapper_ts;

use clap::Subcommand;
use std::path::PathBuf;

/// The arguments every wrapper command shares.
#[derive(clap::Args)]
pub struct WrapperArgs {
    /// Directory of the Layer 2 crate (holds Cargo.toml and src/)
    #[arg(long = "crate")]
    krate: PathBuf,
    /// The SPEC whose front matter lists `sdk_surfaces`
    #[arg(long, default_value = "SPEC.md")]
    spec: PathBuf,
    /// The package directory; the wrapper's package is the `name` of the
    /// `package.json` tracked in it
    #[arg(long)]
    out: PathBuf,
    /// The file descriptor set that declares every message the exports cross
    /// as; a message it lacks, or whose fields differ from the parameters,
    /// fails the command
    #[arg(long)]
    descriptor: PathBuf,
    /// The directory of the uniffi bindgen output a Kotlin, Swift, Pigeon or
    /// Python wrapper copies verbatim as its Layer 1; the TypeScript commands
    /// ignore it
    #[arg(long)]
    bindings: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum Wrapper {
    /// Write the TypeScript sources, manifest and `l2-methods.json`
    Typescript {
        #[command(flatten)]
        args: WrapperArgs,
        /// The SHA-256 (64 lowercase hex digits) of the wasm module the
        /// package loads; `build-ts` stamps the digest of the module it built
        #[arg(long)]
        wasm_sha256: String,
    },
    /// Write the Kotlin package that carries the uniffi bindings as its Layer 1
    Kotlin(WrapperArgs),
    /// Write the Swift package: its wrapper sources, manifest and
    /// `l2-methods.json`, and the uniffi bindings copied as they are
    Swift(WrapperArgs),
    /// Build the wasm, bind it and compile the package
    BuildTs {
        #[command(flatten)]
        args: WrapperArgs,
        /// Cargo target directory of the wasm build
        #[arg(long, default_value = "target")]
        target_dir: PathBuf,
        /// Build only what the package publishes, leaving out the test-only
        /// entry
        #[arg(long)]
        published_only: bool,
    },
    /// Print the one package the SPEC declares for a uniffi-bound language
    Package {
        /// The SPEC whose front matter lists `sdk_surfaces`
        #[arg(long, default_value = "SPEC.md")]
        spec: PathBuf,
        /// The language whose package is wanted
        #[arg(long)]
        language: wrapper_package::FfiLanguage,
    },
    /// Print the `api-bones.sdk-size/v1` document of a built SDK package
    Size {
        /// The module, as the package ships it
        #[arg(long)]
        wasm: PathBuf,
        /// The wasm-bindgen glue
        #[arg(long)]
        glue: PathBuf,
        /// The directory of the generated TypeScript
        #[arg(long = "typescript")]
        typescript: PathBuf,
        /// The crate it was built from
        #[arg(long = "crate-name")]
        crate_name: String,
        /// Write the document to `sdk-size.json` in this package, the record
        /// `build-ts` holds the module and glue to, instead of printing it
        #[arg(long, value_name = "PACKAGE")]
        record: Option<PathBuf>,
    },
}

pub fn cmd_wrapper(command: Wrapper) -> anyhow::Result<()> {
    match command {
        Wrapper::Typescript { args, wasm_sha256 } => {
            refuse_bindings(&args)?;
            let mut package = wrapper_package::package_of(&args.spec, &args.krate, &args.out)?;
            package.wasm_sha256 = wasm_sha256;
            let model = features::read_supported_model(&args.krate)?;
            let contract = wrapper_common::Contract::read(&args.descriptor)?;
            wrapper_files::write(
                &args.out,
                &wrapper_ts::generate(&model, &package, &contract)?,
            )
        }
        Wrapper::Swift(args) => wrapper_swift::run(&args),
        Wrapper::BuildTs {
            args,
            target_dir,
            published_only,
        } => {
            refuse_bindings(&args)?;
            build_ts::run_build(
                &args.spec,
                &args.krate,
                &args.out,
                &target_dir,
                &args.descriptor,
                published_only,
            )
        }
        Wrapper::Package { spec, language } => {
            println!("{}", wrapper_package::ffi_package(&spec, language)?);
            Ok(())
        }
        Wrapper::Kotlin(args) => wrapper_kotlin::run(&args),
        Wrapper::Size {
            wasm,
            glue,
            typescript,
            crate_name,
            record,
        } => {
            let document = size::document(&wasm, &glue, &typescript, &crate_name)?;
            match record {
                Some(package) => size::record(&package, &document)?,
                None => print!("{document}"),
            }
            Ok(())
        }
    }
}

/// The TypeScript wrapper binds no uniffi output, so a `--bindings` there is a
/// mistake.
fn refuse_bindings(args: &WrapperArgs) -> anyhow::Result<()> {
    anyhow::ensure!(
        args.bindings.is_none(),
        "--bindings is the uniffi output of the Kotlin, Swift, Pigeon and Python wrappers; the TypeScript wrapper binds wasm"
    );
    Ok(())
}

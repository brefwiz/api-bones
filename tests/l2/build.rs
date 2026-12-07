// SPDX-License-Identifier: MIT
//! Generates the Layer 1 types of the `Numbers`, `Widgets`, `Events` and
//! `Session` contract services from the contract protos this crate owns under
//! `proto/`, which the Rust and TypeScript lanes read from here, so there is
//! one proto source and no copy. The shipped `bones/v1` protos come from
//! `api-bones-protos`.

use std::path::{Path, PathBuf};

const PAGES: &str = "contract/v1/pages.proto";
const WIDGETS: &str = "contract/v1/widgets.proto";
const EVENTS: &str = "contract/v1/events.proto";
const SESSION: &str = "contract/v1/session.proto";
const SDK_EVENTS: &str = "contract/sdk/v1/events.proto";
const SDK_NUMBERS: &str = "contract/sdk/v1/numbers.proto";
const SDK_WIDGETS: &str = "contract/sdk/v1/widgets.proto";
const REFUSALS: &str = "api_bones/v1/refusals.proto";
const PAGINATION: &str = "bones/v1/pagination.proto";
const BATCH: &str = "bones/v1/batch.proto";
const ERRORS: &str = "bones/v1/errors.proto";
const ANNOTATIONS: &str = "bones/v1/annotations.proto";
const CATALOGS: &str = "catalogs/errors";
const EMITTER: &str = "api-bones-test-service";
/// The `service` of `SPEC.md`: the emitter of the contract's error enums.
const SERVICE: &str = "api-bones";

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    // Read at run time: a cached build script binary keeps the path of the
    // checkout that compiled it, and `env!` would bake that path in.
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    let contract = manifest.join("proto");
    let bones = out_dir.join("bones-protos");
    write_bones_protos(&bones);

    let mut compiler = protox::Compiler::new([&contract, &bones]).expect("proto include paths");
    compiler.include_imports(true);
    compiler
        .open_files([
            PAGES,
            WIDGETS,
            EVENTS,
            SESSION,
            SDK_EVENTS,
            SDK_NUMBERS,
            SDK_WIDGETS,
            REFUSALS,
        ])
        .expect("compile the contract protos");
    let descriptor_set = out_dir.join("l2.fds");
    let encoded = compiler.encode_file_descriptor_set();
    std::fs::write(&descriptor_set, &encoded).expect("write descriptor set");
    let readers = api_bones_sdk_model::readers::rust_error_readers(&encoded, SERVICE)
        .expect("generate the contract error readers");
    std::fs::write(out_dir.join("error_readers.rs"), readers).expect("write the error readers");

    connectrpc_build::Config::new()
        .files(&[
            PAGES,
            PAGINATION,
            WIDGETS,
            EVENTS,
            SESSION,
            SDK_EVENTS,
            SDK_NUMBERS,
            SDK_WIDGETS,
            BATCH,
            ERRORS,
            ANNOTATIONS,
        ])
        .descriptor_set(&descriptor_set)
        .generate_json(true)
        .emit_register_fn(false)
        .emit_rerun_directives(false)
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate the contract protos");

    emit_error_catalogs();

    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-env-changed=BREFWIZ_CODEGEN_INPUTS_SHA");
}

/// The service's own error catalogs: the table `l2!` registers, checked
/// against the two codes and their typed arguments the fixture declares.
fn emit_error_catalogs() {
    use api_bones_i18n::{ArgDeclaration, ArgKind};
    use std::collections::BTreeMap;

    let declare = |name: &str, kind| ArgDeclaration {
        name: name.to_owned(),
        kind,
    };
    let codes = BTreeMap::from([
        (
            "WIDGET_LOCKED".to_owned(),
            vec![declare("holder", ArgKind::String)],
        ),
        (
            "WIDGET_EMBARGOED".to_owned(),
            vec![declare("until", ArgKind::Timestamp)],
        ),
    ]);
    api_bones_i18n::check_error_catalogs(CATALOGS, EMITTER, &codes);
    api_bones_i18n::build::emit_error_catalog_table(CATALOGS, EMITTER);
}

/// Writes the shipped `bones/v1` protos under `root`, at the import paths the
/// contract protos use.
fn write_bones_protos(root: &Path) {
    for (relative, bytes) in api_bones_protos::files() {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("a proto path has a directory"))
            .expect("create the bones proto directory");
        std::fs::write(path, bytes).expect("write a bones proto");
    }
}

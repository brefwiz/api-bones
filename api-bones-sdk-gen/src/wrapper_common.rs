// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What every wrapper generator reads the same way: the descriptor set that
//! declares the messages the exports cross as, the parameters of an export
//! bound to the fields of its args message, the options of the clients, the
//! uniffi output a native wrapper carries and the spelling of the names.
//!
//! A wrapper maps a field to its own language's type and nothing else; the
//! rules that decide which fields there are, and which are refused, live here
//! once.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use api_bones_sdk_model::{Client, Export, Input, Model, Param};
use prost_reflect::{DescriptorPool, FieldDescriptor, MessageDescriptor};

use crate::wrapper_files::File;

/// The file descriptor set that declares every message the exports cross as.
#[derive(Debug)]
pub(crate) struct Contract {
    pool: DescriptorPool,
}

impl Contract {
    /// Reads the descriptor set at `path`.
    ///
    /// # Errors
    ///
    /// A file that cannot be read, or one [`Contract::decode`] refuses.
    pub(crate) fn read(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("cannot read the descriptor set {}", path.display()))?;
        Self::decode(&bytes).with_context(|| format!("invalid descriptor set {}", path.display()))
    }

    /// The contract of an encoded `FileDescriptorSet`.
    ///
    /// # Errors
    ///
    /// Bytes that are not a descriptor set, or a set that holds no file.
    pub(crate) fn decode(bytes: &[u8]) -> anyhow::Result<Self> {
        let pool = DescriptorPool::decode(bytes)?;
        ensure!(pool.files().next().is_some(), "the descriptor set is empty");
        Ok(Self { pool })
    }

    pub(crate) fn message(&self, full_name: &str) -> anyhow::Result<MessageDescriptor> {
        // A set built from the contract protos alone leaves out a well-known
        // type no proto imports, such as the `Empty` of a zero-argument export.
        self.pool
            .get_message_by_name(full_name)
            .or_else(|| DescriptorPool::global().get_message_by_name(full_name))
            .ok_or_else(|| anyhow!("message `{full_name}` is missing from the descriptor set"))
    }
}

/// The args message of `export` and the fields its parameters bind to, in
/// parameter order. A language maps each field to its own type.
///
/// A message that takes the parameters one by one must declare exactly those
/// fields; a message that is the parameter itself contributes every field it
/// declares. A name in `reserved` is one the generated body owns.
///
/// # Errors
///
/// An args message the descriptor set lacks, one whose field names are not
/// exactly the parameter names, a zero-parameter export whose args are not
/// `google.protobuf.Empty`, and a parameter named as a reserved name.
pub(crate) fn bound_fields(
    contract: &Contract,
    export: &Export,
    reserved: &[&str],
) -> anyhow::Result<(MessageDescriptor, Vec<FieldDescriptor>)> {
    let args = export.args.full_name();
    let message = contract.message(args)?;
    let at = || format!("`{}` (args `{args}`)", export.method);
    let names: Vec<String> = match &export.input {
        Input::Fields(params) => {
            if params.is_empty() {
                ensure!(
                    args == "google.protobuf.Empty",
                    "{} takes no parameter, so its args are `google.protobuf.Empty`",
                    at()
                );
            }
            let wanted: BTreeSet<String> = params.iter().map(Param::json_name).collect();
            let declared: BTreeSet<String> =
                message.fields().map(|f| f.json_name().to_owned()).collect();
            ensure!(
                wanted == declared,
                "{}: the message declares fields {declared:?} but the parameters are {wanted:?}",
                at()
            );
            params.iter().map(Param::json_name).collect()
        }
        // The parameter is the message itself: every declared field is an
        // argument, whatever the Rust signature spells.
        Input::Message(_) => message.fields().map(|f| f.json_name().to_owned()).collect(),
    };
    let mut bound = Vec::new();
    for name in names {
        ensure!(
            !reserved.contains(&name.as_str()),
            "{}: parameter `{name}` takes a name the generated body owns ({})",
            at(),
            reserved.join(", ")
        );
        let field = message
            .fields()
            .find(|f| f.json_name() == name)
            .ok_or_else(|| anyhow!("{}: no field `{name}`", at()))?;
        bound.push(field);
    }
    Ok((message, bound))
}

/// The fields of the options message of every client that has one, each with
/// its client, in client order.
///
/// # Errors
///
/// An options message the descriptor set lacks, and an option that carries
/// transport trust or names the server, however deeply nested (see
/// [`crate::option_guard::check_options`]).
pub(crate) fn option_fields<'m>(
    contract: &Contract,
    model: &'m Model,
) -> anyhow::Result<Vec<(&'m Client, FieldDescriptor)>> {
    let mut found = Vec::new();
    for client in &model.clients {
        let Some(options) = &client.options else {
            continue;
        };
        let message = contract.message(&options.full_name)?;
        crate::option_guard::check_options(&message)
            .with_context(|| format!("the options of `{}`", client.ty))?;
        found.extend(message.fields().map(|field| (client, field)));
    }
    Ok(found)
}

/// Adds the option `name` of type `ty`, taken by the client `client`, to the
/// union of the options of every client, in order of first appearance.
///
/// # Errors
///
/// An option another client already takes with a different type.
pub(crate) fn merge_option(
    union: &mut Vec<(String, String)>,
    name: String,
    ty: String,
    client: &str,
) -> anyhow::Result<()> {
    match union.iter().find(|(seen, _)| *seen == name) {
        Some((_, seen)) if *seen != ty => Err(anyhow!(
            "option `{name}` of `{client}` is `{ty}` but another client takes it as `{seen}`"
        )),
        Some(_) => Ok(()),
        None => {
            union.push((name, ty));
            Ok(())
        }
    }
}

/// `name` with its first character upper-cased.
pub(crate) fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `name` with its first character lower-cased.
pub(crate) fn lower_first(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `Svc` of the service `svc`, as a type-name prefix.
pub(crate) fn service_pascal(service: &str) -> String {
    service
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(pascal)
        .collect()
}

/// The `name` of the `[package]` table of the manifest in `krate`.
///
/// # Errors
///
/// A manifest that cannot be read or names no crate.
pub(crate) fn crate_name(krate: &Path) -> anyhow::Result<String> {
    let path = krate.join("Cargo.toml");
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    text.lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let value = line.strip_prefix("name")?.trim_start().strip_prefix('=')?;
            Some(value.trim().trim_matches('"').to_owned())
        })
        .ok_or_else(|| anyhow!("{} names no crate", path.display()))
}

/// The model of the crate, the contract of the descriptor set and the
/// bindings directory `args` name; `missing_bindings` is the refusal when
/// `--bindings` is absent.
///
/// # Errors
///
/// A crate or descriptor set that cannot be read, and a missing `--bindings`.
pub(crate) fn read_inputs<'a>(
    args: &'a crate::WrapperArgs,
    missing_bindings: &'static str,
) -> anyhow::Result<(Model, Contract, &'a Path)> {
    let model = crate::features::read_model(&args.krate)?;
    let contract = Contract::read(&args.descriptor)?;
    let root = args
        .bindings
        .as_deref()
        .ok_or_else(|| anyhow!(missing_bindings))?;
    Ok((model, contract, root))
}

/// Every file under `root`: its path relative to `root`, with `/` separators,
/// and its text, in path order.
///
/// # Errors
///
/// A root that is missing or holds no file, and a file that is not text.
pub(crate) fn read_bindings(root: &Path) -> anyhow::Result<Vec<File>> {
    let mut paths = Vec::new();
    collect(root, &mut paths)?;
    ensure!(
        !paths.is_empty(),
        "the bindings directory {} holds no file",
        root.display()
    );
    paths.sort();
    let mut files = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let relative = path.strip_prefix(root).expect("under the root");
        files.push((relative.to_string_lossy().replace('\\', "/"), text));
    }
    Ok(files)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries =
        std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::testkit::{compile, descriptor_file, scratch};
    use super::*;
    use api_bones_sdk_model::{ProtoRef, Return, Shape, Wire};

    fn contract_of(messages: &str) -> Contract {
        compile(&format!(
            "syntax = \"proto3\";\npackage t.v1;\n{messages}\n"
        ))
    }

    fn message_wire(name: &str) -> Wire {
        Wire::Message(ProtoRef {
            path: format!("t::{name}"),
            full_name: format!("t.v1.{name}"),
        })
    }

    fn param(name: &str) -> Param {
        Param {
            name: name.to_owned(),
            ty: "String".to_owned(),
            by_ref: false,
        }
    }

    fn export_of(input: Input, args: Wire) -> Export {
        Export {
            method: "get".to_owned(),
            shape: Shape::Method,
            sync: false,
            surface: "sdk-call".to_owned(),
            input,
            args,
            ret: Return::Unit,
        }
    }

    fn fields_of(params: &[&str], args: Wire) -> Export {
        export_of(
            Input::Fields(params.iter().map(|name| param(name)).collect()),
            args,
        )
    }

    fn json_names(fields: &[FieldDescriptor]) -> Vec<String> {
        fields.iter().map(|f| f.json_name().to_owned()).collect()
    }

    #[test]
    fn a_well_known_type_no_proto_imports_still_resolves() {
        let contract = compile("syntax = \"proto3\"; package t.v1; message A { uint32 a = 1; }");
        assert_eq!(
            contract
                .message("google.protobuf.Empty")
                .expect("well-known")
                .full_name(),
            "google.protobuf.Empty"
        );
        assert!(contract.message("t.v1.Missing").is_err());
    }

    #[test]
    fn a_descriptor_set_must_hold_a_file_and_be_readable() {
        assert!(
            Contract::decode(&[])
                .expect_err("empty")
                .to_string()
                .contains("empty")
        );
        assert!(Contract::decode(&[0xff, 0xff]).is_err());
        let missing = Contract::read(Path::new("/nonexistent/contract.fds")).expect_err("refused");
        assert!(format!("{missing:#}").contains("cannot read the descriptor set"));
        let dir = scratch("fds-invalid");
        std::fs::write(dir.join("c.fds"), [0xff, 0xff]).expect("file");
        let invalid = Contract::read(&dir.join("c.fds")).expect_err("refused");
        assert!(format!("{invalid:#}").contains("invalid descriptor set"));
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_descriptor_set_on_disk_is_read_back() {
        let path = descriptor_file("read-back");
        let contract = Contract::read(&path).expect("read");
        assert!(contract.message("contract.v1.Widget").is_ok());
        std::fs::remove_file(path).expect("cleaned");
    }

    #[test]
    fn parameters_bind_to_the_fields_in_parameter_order() {
        let contract = contract_of("message Args { string id = 1; optional uint32 limit = 2; }");
        let export = fields_of(&["limit", "id"], message_wire("Args"));
        let (message, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(message.full_name(), "t.v1.Args");
        assert_eq!(json_names(&fields), ["limit", "id"]);
    }

    #[test]
    fn an_export_with_no_parameter_binds_no_field_to_the_empty_message() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&[], Wire::Empty);
        let (message, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(message.full_name(), "google.protobuf.Empty");
        assert!(fields.is_empty());
    }

    #[test]
    fn an_export_with_no_parameter_whose_args_are_not_empty_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&[], message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "`get` (args `t.v1.Args`) takes no parameter, so its args are `google.protobuf.Empty`"
        );
    }

    #[test]
    fn an_args_message_whose_fields_are_not_the_parameters_is_refused() {
        let contract = contract_of("message Args { string name = 1; }");
        let export = fields_of(&["id"], message_wire("Args"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "`get` (args `t.v1.Args`): the message declares fields {\"name\"} but the parameters are {\"id\"}"
        );
    }

    #[test]
    fn an_args_message_the_descriptor_set_lacks_is_refused() {
        let contract = contract_of("message Args { string id = 1; }");
        let export = fields_of(&["id"], message_wire("Absent"));
        let refused = bound_fields(&contract, &export, &[]).expect_err("refused");
        assert!(refused.to_string().contains("t.v1.Absent"), "{refused}");
    }

    #[test]
    fn a_message_parameter_takes_every_declared_field_in_proto_order() {
        let contract = contract_of("message Args { string id = 1; uint32 limit = 2; }");
        let export = export_of(Input::Message(param("args")), message_wire("Args"));
        let (_, fields) = bound_fields(&contract, &export, &[]).expect("bound");
        assert_eq!(json_names(&fields), ["id", "limit"]);
    }

    #[test]
    fn a_parameter_may_not_take_a_reserved_name_by_either_input() {
        let contract = contract_of("message Args { string request = 1; }");
        for export in [
            fields_of(&["request"], message_wire("Args")),
            export_of(Input::Message(param("args")), message_wire("Args")),
        ] {
            let refused =
                bound_fields(&contract, &export, &["request", "ctx"]).expect_err("refused");
            assert_eq!(
                refused.to_string(),
                "`get` (args `t.v1.Args`): parameter `request` takes a name the generated body owns (request, ctx)"
            );
            assert!(bound_fields(&contract, &export, &[]).is_ok());
        }
    }

    fn model_with(contract: &str, message: &str) -> (Contract, Model) {
        let model = Model {
            clients: vec![Client {
                ty: "NumbersClient".to_owned(),
                module: false,
                surface: "sdk-call".to_owned(),
                proto: None,
                exports: Vec::new(),
                options: Some(ProtoRef {
                    path: format!("t::{message}"),
                    full_name: format!("t.v1.{message}"),
                }),
            }],
            ..Model::default()
        };
        (contract_of(contract), model)
    }

    fn refusal(contract: &str, message: &str) -> String {
        let (contract, model) = model_with(contract, message);
        format!(
            "{:#}",
            option_fields(&contract, &model).expect_err("refused")
        )
    }

    #[test]
    fn the_options_of_every_client_come_with_their_client() {
        let (contract, mut model) = model_with(
            "message Options { uint32 page_size = 1; string tenant = 2; }",
            "Options",
        );
        let mut bare = model.clients[0].clone();
        bare.ty = "BareClient".to_owned();
        bare.options = None;
        model.clients.push(bare);
        let found = option_fields(&contract, &model).expect("allowed");
        let named: Vec<(&str, &str)> = found
            .iter()
            .map(|(client, field)| (client.ty.as_str(), field.json_name()))
            .collect();
        assert_eq!(
            named,
            [("NumbersClient", "pageSize"), ("NumbersClient", "tenant")]
        );
    }

    #[test]
    fn an_option_naming_a_root_pin_verifier_or_address_is_refused() {
        for (field, name) in [
            ("string ca_pem = 1;", "ca_pem"),
            ("string host = 1;", "host"),
            ("string base_url = 1;", "base_url"),
            ("string spki_pin = 1;", "spki_pin"),
        ] {
            let refused = refusal(&format!("message Options {{ {field} }}"), "Options");
            assert!(
                refused.contains(&format!("option `Options.{name}`")),
                "{refused}"
            );
            assert!(
                refused.contains("the options of `NumbersClient`"),
                "{refused}"
            );
        }
    }

    #[test]
    fn trust_nested_in_a_message_typed_option_is_refused() {
        let refused = refusal(
            "message TransportSettings { string ca_pem = 1; }\nmessage Options { TransportSettings transport = 1; }",
            "Options",
        );
        assert!(
            refused.contains("option `Options.transport.ca_pem`"),
            "{refused}"
        );
    }

    #[test]
    fn a_message_typed_option_named_for_tls_is_refused() {
        let refused = refusal(
            "message TlsSettings { uint32 level = 1; }\nmessage Options { TlsSettings settings = 1; }",
            "Options",
        );
        assert!(refused.contains("holds `t.v1.TlsSettings`"), "{refused}");
    }

    #[test]
    fn an_options_message_the_descriptor_set_lacks_is_refused() {
        let (contract, mut model) =
            model_with("message Options { uint32 page_size = 1; }", "Options");
        model.clients[0].options = Some(ProtoRef {
            path: "t::Absent".to_owned(),
            full_name: "t.v1.Absent".to_owned(),
        });
        let refused = option_fields(&contract, &model).expect_err("refused");
        assert!(refused.to_string().contains("t.v1.Absent"), "{refused}");
    }

    #[test]
    fn one_option_with_two_types_is_refused_and_the_union_keeps_first_appearance() {
        let mut union = Vec::new();
        merge_option(&mut union, "tenant".into(), "string".into(), "A").expect("first");
        merge_option(&mut union, "retries".into(), "bigint".into(), "A").expect("second");
        merge_option(&mut union, "tenant".into(), "string".into(), "B").expect("same type");
        let refused =
            merge_option(&mut union, "tenant".into(), "bigint".into(), "B").expect_err("refused");
        assert_eq!(
            refused.to_string(),
            "option `tenant` of `B` is `bigint` but another client takes it as `string`"
        );
        assert_eq!(
            union,
            [
                ("tenant".to_owned(), "string".to_owned()),
                ("retries".to_owned(), "bigint".to_owned())
            ]
        );
    }

    #[test]
    fn a_service_and_a_type_become_names() {
        assert_eq!(service_pascal("api-bones test"), "ApiBonesTest");
        assert_eq!(service_pascal("api-bones"), "ApiBones");
        assert_eq!(lower_first("ApiBonesTest"), "apiBonesTest");
        assert_eq!(pascal("widgetId"), "WidgetId");
        assert_eq!(lower_first(""), "");
        assert_eq!(pascal(""), "");
    }

    #[test]
    fn the_crate_name_is_the_name_of_the_package_table() {
        let dir = scratch("crate-name");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nname = \"not-this\"\n\n[package]\nversion = \"1.0.0\"\nname = \"widgets-l2\"\n\n[dependencies]\nname = \"nor-this\"\n",
        )
        .expect("manifest");
        assert_eq!(crate_name(&dir).expect("a name"), "widgets-l2");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_manifest_that_is_missing_or_names_no_crate_is_refused() {
        let dir = scratch("crate-name-refused");
        let missing = crate_name(&dir).expect_err("no manifest");
        assert!(missing.to_string().contains("cannot read"), "{missing}");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nversion = \"1.0.0\"\n\n[dependencies]\nname = \"nope\"\n",
        )
        .expect("manifest");
        let unnamed = crate_name(&dir).expect_err("no name");
        assert!(unnamed.to_string().contains("names no crate"), "{unnamed}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn the_bindings_are_read_in_path_order_with_relative_paths() {
        let dir = scratch("bindings");
        std::fs::create_dir_all(dir.join("b/c")).expect("nested");
        std::fs::write(dir.join("z.kt"), "z").expect("file");
        std::fs::write(dir.join("b/c/y.kt"), "y").expect("file");
        std::fs::write(dir.join("a.kt"), "a").expect("file");
        let files = read_bindings(&dir).expect("read");
        assert_eq!(
            files,
            [
                ("a.kt".to_owned(), "a".to_owned()),
                ("b/c/y.kt".to_owned(), "y".to_owned()),
                ("z.kt".to_owned(), "z".to_owned()),
            ]
        );
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_bindings_directory_that_is_missing_empty_or_not_text_is_refused() {
        let dir = scratch("bindings-refused");
        let empty = read_bindings(&dir).expect_err("empty");
        assert!(empty.to_string().contains("holds no file"), "{empty}");
        let missing = read_bindings(&dir.join("absent")).expect_err("missing");
        assert!(missing.to_string().contains("cannot read"), "{missing}");
        std::fs::write(dir.join("blob.bin"), [0xff, 0xfe]).expect("file");
        let binary = read_bindings(&dir).expect_err("not text");
        assert!(binary.to_string().contains("cannot read"), "{binary}");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }
}

/// What the tests build contracts from: protos compiled in memory or the
/// contract protos of the test service.
#[cfg(test)]
pub(crate) mod testkit {
    use super::Contract;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) const TEST_REGISTRY: &str = "https://registry.example.test/npm/";

    /// A runtime package beside the SPEC in `spec_dir`, with `package_json`.
    pub(crate) fn runtime_at(spec_dir: &Path, package_json: &str) {
        let home = spec_dir.join("api-bones-sdk-runtime-ts");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::write(home.join("package.json"), package_json).expect("package.json");
    }

    pub(crate) const RUNTIME_JSON: &str = "{\"name\":\"@brefwiz/api-bones-sdk-runtime\"}";
    pub(crate) const REGISTRY_RUNTIME_JSON: &str = "{\"name\":\"@brefwiz/api-bones-sdk-runtime\",\"publishConfig\":{\"registry\":\"https://registry.example.test/npm/\"}}";

    pub(crate) fn scratch(tag: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wrapper-ts-kit-{}-{tag}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    /// The contract of one proto file, `t/v1/t.proto`, with the well-known
    /// imports protox ships.
    pub(crate) fn compile(proto: &str) -> Contract {
        let dir = scratch("compile");
        std::fs::create_dir_all(dir.join("t/v1")).expect("a directory");
        std::fs::write(dir.join("t/v1/t.proto"), proto).expect("a proto");
        let mut compiler = protox::Compiler::new([&dir]).expect("include paths");
        compiler.include_imports(true);
        compiler.open_file("t/v1/t.proto").expect("a valid proto");
        let contract = Contract::decode(&compiler.encode_file_descriptor_set()).expect("a set");
        std::fs::remove_dir_all(&dir).expect("cleaned");
        contract
    }

    fn protos_under(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("a proto directory")
            .map(|entry| entry.expect("an entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                protos_under(root, &path, out);
            } else if path.extension().is_some_and(|ext| ext == "proto") {
                let relative = path.strip_prefix(root).expect("under the root");
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    /// The encoded descriptor set of every contract proto of the test
    /// service, with the shipped `bones` protos they import.
    fn encoded(tag: &str) -> Vec<u8> {
        let dir = scratch(tag);
        for (relative, bytes) in api_bones_protos::files() {
            let path = dir.join(relative);
            std::fs::create_dir_all(path.parent().expect("a directory")).expect("created");
            std::fs::write(path, bytes).expect("a proto");
        }
        let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/l2/proto");
        let mut files = Vec::new();
        protos_under(&contract, &contract, &mut files);
        let mut compiler = protox::Compiler::new([&contract, &dir]).expect("include paths");
        compiler.include_imports(true);
        compiler
            .open_files(&files)
            .expect("the contract protos compile");
        let bytes = compiler.encode_file_descriptor_set();
        std::fs::remove_dir_all(&dir).expect("cleaned");
        bytes
    }

    /// The contract of the test service.
    pub(crate) fn contract() -> Contract {
        Contract::decode(&encoded("contract")).expect("a set")
    }

    /// The descriptor set of the test service, written to a file of its own.
    pub(crate) fn descriptor_file(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("wrapper-ts-{}-{tag}.fds", std::process::id()));
        std::fs::write(&path, encoded(&format!("file-{tag}"))).expect("a descriptor set");
        path
    }
}

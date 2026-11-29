// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane kotlin`: the Kotlin program that runs the commands of the test lane
//! harness against the Kotlin wrapper of a Layer 2 crate.
//!
//! The program is one file, `LaneDispatch.kt`. Its client opens and export
//! calls are generated from the crate's `#[client]` items, the descriptor set
//! that declares the messages the exports cross as and the `l2-methods.json`
//! the wrapper wrote; everything else is fixed text (`lane_kotlin.kt.tmpl`).
//! The file names no export that is not in `l2-methods.json` and omits none,
//! so a dispatch that no longer matches the wrapper is refused here, not by a
//! failing scenario. It carries the license of the lane crate that loads it,
//! not the license of the wrapper it drives.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, ensure};
use api_bones_sdk_model::{
    Client, Export, HandleKind, Model, Return, Shape, Wire, Wrapper, export_name, typescript_name,
};

use api_bones_sdk_gen::wrapper_common::{Contract, crate_license, lower_first, service_pascal};
use api_bones_sdk_gen::wrapper_kotlin::{Arg, Conv, arg_of, args_of, item_class, message_class};
use api_bones_sdk_gen::wrapper_ts::WRAPPER_PLACEHOLDER_VERSION;

/// The fixed text of the program; the generated arms and names fill its `@`
/// placeholders.
const TEMPLATE: &str = include_str!("lane_kotlin.kt.tmpl");

/// The most differing lines `--check` prints.
const SHOWN_DIFFERENCES: usize = 20;

#[derive(clap::Args)]
pub(crate) struct LaneKotlinArgs {
    /// Directory of the Layer 2 crate (holds Cargo.toml and src/)
    #[arg(long = "crate")]
    krate: PathBuf,
    /// The file descriptor set that declares every message the exports cross
    /// as; the Java class names of the arguments come from it
    #[arg(long)]
    descriptor: PathBuf,
    /// The `l2-methods.json` of the Kotlin wrapper: its `package` is the
    /// wrapper the program drives and its exports are the ones it must call
    #[arg(long)]
    methods: PathBuf,
    /// Directory of the lane crate that loads the program; its Cargo.toml
    /// `license` is the license the file states
    #[arg(long)]
    lane_crate: PathBuf,
    /// The file to write
    #[arg(long)]
    out: PathBuf,
    /// Write nothing; fail with the differing lines when `--out` is not what
    /// would be written
    #[arg(long)]
    check: bool,
}

/// What the program needs of the wrapper's `l2-methods.json`.
struct Methods {
    service: String,
    package: String,
    /// The exports, in the document's order.
    exports: Vec<String>,
}

/// Writes, or with `--check` verifies, the dispatch file described by `args`.
///
/// # Errors
///
/// A crate, descriptor set or methods document that cannot be read, a crate
/// whose exports differ from the document's, an export the contract cannot
/// spell, a stale file under `--check`, and an I/O error.
pub(crate) fn run(args: &LaneKotlinArgs) -> anyhow::Result<()> {
    let model = api_bones_sdk_gen::features::read_model(&args.krate)?;
    let contract = Contract::read(&args.descriptor)?;
    let methods = read_methods(&args.methods)?;
    let license = crate_license(&args.lane_crate)?;
    let text = render(&model, &contract, &methods, &license)?;
    if args.check {
        let found = std::fs::read_to_string(&args.out)
            .with_context(|| format!("cannot read {}", args.out.display()))?;
        ensure!(
            found == text,
            "{} is out of date; run `api-bones-sdk-call-gen lane kotlin` to rewrite it\n{}",
            args.out.display(),
            differences(&found, &text)
        );
        return Ok(());
    }
    if let Some(parent) = args.out.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(&args.out, text).with_context(|| format!("cannot write {}", args.out.display()))
}

/// The service, Kotlin package and exports of the document at `path`.
fn read_methods(path: &Path) -> anyhow::Result<Methods> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let document: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))?;
    let field = |value: &serde_json::Value, key: &str| -> anyhow::Result<String> {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("{} has no string `{key}`", path.display()))
    };
    let exports = document
        .get("methods")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow!("{} has no `methods` list", path.display()))?
        .iter()
        .map(|method| field(method, "export"))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(Methods {
        service: field(&document, "service")?,
        package: field(&document, "package")?,
        exports,
    })
}

/// The text of `LaneDispatch.kt`.
///
/// # Errors
///
/// A crate and a methods document that list different exports, and an export
/// the contract cannot spell as a call.
fn render(
    model: &Model,
    contract: &Contract,
    methods: &Methods,
    license: &str,
) -> anyhow::Result<String> {
    same_exports(model, methods)?;
    let service = service_pascal(&methods.service);
    let mut open = String::new();
    let mut calls = String::new();
    let mut opened = Vec::new();
    for client in &model.clients {
        if !client.module && client.exports.iter().any(|e| e.shape == Shape::Method) {
            open.push_str(&open_arm(contract, &service, client)?);
            opened.push(client);
        }
        for export in &client.exports {
            calls.push_str(&call_arm(contract, &methods.service, client, export)?);
        }
    }
    open.push_str(&sdk_arm(&service, &opened));
    let mut exports = String::new();
    for export in &methods.exports {
        let _ = writeln!(exports, "    \"{export}\",");
    }
    let header = format!(
        "// SPDX-License-Identifier: {license}\n// Generated by api-bones-sdk-gen lane kotlin; do not edit.\n"
    );
    Ok(TEMPLATE
        .replace("@HEADER@", &header)
        .replace("@LANE_PACKAGE@", &format!("{}.lane", methods.package))
        .replace("@WRAPPER@", &methods.package)
        .replace("@ERROR@", &format!("{service}Error"))
        .replace("@VERSION@", WRAPPER_PLACEHOLDER_VERSION)
        .replace("@EXPORTS@", &exports)
        .replace("@OPEN@", &open)
        .replace("@CALL@", &calls))
}

/// Refuses a crate whose exports are not the document's: a dispatch built
/// from either would call an export that is gone or miss one that was added.
fn same_exports(model: &Model, methods: &Methods) -> anyhow::Result<()> {
    let mut crate_side = BTreeSet::new();
    for client in &model.clients {
        for export in &client.exports {
            crate_side.insert(export_name(&methods.service, &client.ty, &export.method)?);
        }
    }
    let listed: BTreeSet<String> = methods.exports.iter().cloned().collect();
    let only_crate: Vec<_> = crate_side.difference(&listed).collect();
    let only_listed: Vec<_> = listed.difference(&crate_side).collect();
    ensure!(
        only_crate.is_empty() && only_listed.is_empty(),
        "the crate and l2-methods.json export different methods: only the crate has {only_crate:?}, only l2-methods.json has {only_listed:?}"
    );
    Ok(())
}

/// The arm of `open` that builds `client`, indented as the template expects.
fn open_arm(contract: &Contract, service: &str, client: &Client) -> anyhow::Result<String> {
    let property = lower_first(&client.ty);
    let options = match &client.options {
        Some(options) => {
            let message = contract.message(&options.full_name)?;
            let mut fields = Vec::new();
            for field in message.fields() {
                let arg = arg_of(&field)?;
                let value = match arg.conv {
                    Conv::Same => format!("m.{}", arg.name),
                    Conv::UInt => format!("m.{}.toUInt()", arg.name),
                    Conv::ULong => format!("m.{}.toULong()", arg.name),
                    Conv::Bytes => format!("m.{}.toByteArray()", arg.name),
                };
                let value = if arg.optional {
                    format!("if (m.has{}()) {value} else null", arg.member)
                } else {
                    value
                };
                fields.push(format!("{} = {value}", arg.name));
            }
            format!(
                ", options = {}.parseFrom(o.options).let {{ m -> {service}SdkOptions({}) }}",
                message_class(&message),
                fields.join(", ")
            )
        }
        None => String::new(),
    };
    Ok(format!(
        "        \"{}\" -> client({service}Sdk(o.baseUrl, Forward(host(o)){options}).{property})\n",
        client.ty
    ))
}

/// The arm of `open` that builds the whole SDK and registers `clients`
/// together. An open that carries no base address passes `null` to the
/// wrapper; Rust decides the refusal, the lane never invents an address.
fn sdk_arm(service: &str, clients: &[&Client]) -> String {
    if clients.is_empty() {
        return String::new();
    }
    let entries = clients
        .iter()
        .map(|client| format!("\"{}\" to s.{}", client.ty, lower_first(&client.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "        \"{service}Sdk\" -> {service}Sdk(if (o.hasBaseUrl()) o.baseUrl else null, Forward(host(o))).let {{ s -> sdk({entries}) }}\n"
    )
}

/// The Kotlin expression that reads the parameter `arg` out of the decoded
/// args message `a`.
fn read_arg(arg: &Arg) -> String {
    let convert = |value: &str| match arg.conv {
        Conv::Same => value.to_owned(),
        Conv::UInt => format!("{value}.toUInt()"),
        Conv::ULong => format!("{value}.toULong()"),
        Conv::Bytes => format!("{value}.toByteArray()"),
    };
    if arg.list {
        let list = format!("a.{}List", arg.name);
        return match arg.conv {
            Conv::Same => list,
            _ => format!("{list}.map {{ {} }}", convert("it")),
        };
    }
    let value = convert(&format!("a.{}", arg.name));
    if arg.optional {
        format!("if (a.has{}()) {value} else null", arg.member)
    } else {
        value
    }
}

/// The arm of `call` that runs `export`, indented as the template expects.
fn call_arm(
    contract: &Contract,
    service: &str,
    client: &Client,
    export: &Export,
) -> anyhow::Result<String> {
    let at = format!("`{}`", export.method);
    let key = export_name(service, &client.ty, &export.method)?;
    let name = typescript_name(&export.method);
    let args = args_of(contract, export)?;
    // The wrapper takes the required parameters first, then the optional ones.
    let mut params: Vec<String> = args
        .iter()
        .filter(|arg| !arg.optional)
        .chain(args.iter().filter(|arg| arg.optional))
        .map(read_arg)
        .collect();
    let call = if export.shape == Shape::Method {
        // A list takes the pages to read ahead, every asynchronous call the
        // trace it continues; the wrapper has no other per-call context.
        if matches!(
            export.ret,
            Return::Handle {
                kind: HandleKind::List,
                ..
            }
        ) {
            params.push("prefetch = prefetch(c.ctx)".to_owned());
        }
        if !export.sync {
            params.push("trace = trace(c.ctx)".to_owned());
        }
        format!("cl<{}>(c).{name}({})", client.ty, params.join(", "))
    } else {
        format!("{name}({})", params.join(", "))
    };
    // A call that answers no value runs as a statement before the report.
    let (statement, report) = match &export.ret {
        Return::Handle { kind, item } => (None, handle_call(contract, *kind, item, &call, &at)?),
        Return::Result { ok: wire, .. } | Return::Value(wire) => match message_expr(wire, &call) {
            Some(message) => (None, format!("ok({message})")),
            None => (
                Some(call),
                "ok(com.google.protobuf.Empty.getDefaultInstance())".to_owned(),
            ),
        },
        Return::Unit => (Some(call), "unit()".to_owned()),
    };
    let body = match &statement {
        Some(statement) => format!("{statement}; {report}"),
        None => report,
    };
    if args.is_empty() {
        let arm = if statement.is_some() {
            format!("{{ {body} }}")
        } else {
            body
        };
        return Ok(format!("        \"{key}\" -> {arm}\n"));
    }
    let class = message_class(&contract.message(export.args.full_name())?);
    Ok(format!(
        "        \"{key}\" -> {class}.parseFrom(c.args).let {{ a -> {body} }}\n"
    ))
}

/// The statement that registers the handle `call` returns: a list as the
/// wrapper's `ListCall`, a batch or stream with the Kotlin that encodes one
/// delivery as the bytes the harness expects.
fn handle_call(
    contract: &Contract,
    kind: HandleKind,
    item: &Wire,
    call: &str,
    at: &str,
) -> anyhow::Result<String> {
    let encode = match kind {
        HandleKind::List => {
            item_class(contract, item, at)?;
            return Ok(format!("walk({call})"));
        }
        HandleKind::Batch => {
            item_class(contract, item, at)?;
            "chunk(it)".to_owned()
        }
        HandleKind::Stream => {
            let message =
                message_expr(item, "it").ok_or_else(|| anyhow!("{at}: a stream yields a value"))?;
            format!("{message}.toByteArray()")
        }
    };
    Ok(format!("handle({call}) {{ {encode} }}"))
}

/// The Kotlin protobuf message that carries `value` of `wire` across the
/// harness; `None` for no value.
fn message_expr(wire: &Wire, value: &str) -> Option<String> {
    let class = match wire {
        Wire::Empty => return None,
        Wire::Message(_) => return Some(value.to_owned()),
        Wire::Wrapper(wrapper) => format!("com.{}", wrapper.full_name()),
    };
    Some(match wire {
        Wire::Wrapper(Wrapper::UInt32) => format!("{class}.of({value}.toInt())"),
        Wire::Wrapper(Wrapper::UInt64) => format!("{class}.of({value}.toLong())"),
        Wire::Wrapper(Wrapper::Bytes) => {
            format!("{class}.of(com.google.protobuf.ByteString.copyFrom({value}))")
        }
        Wire::Wrapper(Wrapper::Timestamp | Wrapper::Duration) => value.to_owned(),
        _ => format!("{class}.of({value})"),
    })
}

/// The lines of `found` that differ from `expected`, at most
/// [`SHOWN_DIFFERENCES`] of them.
fn differences(found: &str, expected: &str) -> String {
    let found: Vec<&str> = found.lines().collect();
    let expected: Vec<&str> = expected.lines().collect();
    let mut out = String::new();
    let mut shown = 0;
    for at in 0..found.len().max(expected.len()) {
        let (have, want) = (found.get(at), expected.get(at));
        if have == want {
            continue;
        }
        if shown == SHOWN_DIFFERENCES {
            out.push_str("...\n");
            break;
        }
        let _ = writeln!(out, "line {}:", at + 1);
        if let Some(line) = have {
            let _ = writeln!(out, "- {line}");
        }
        if let Some(line) = want {
            let _ = writeln!(out, "+ {line}");
        }
        shown += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapper_common::testkit::{
        compile, contract, descriptor_file, export_of, message_wire as message, scratch,
    };
    use api_bones_sdk_model::{ErrorRef, ProtoRef};

    const DEFINITIONS: &str = "message Args { string id = 1; optional uint32 limit = 2; repeated string tags = 3; repeated uint32 sizes = 4; bytes blob = 5; uint64 serial = 6; repeated bytes parts = 7; }\n\
         message Opts { string x = 1; }\n\
         message Item { string id = 1; }\n\
         message One { string id = 1; }";

    fn definitions() -> Contract {
        compile(&format!(
            "syntax = \"proto3\";\npackage t.v1;\n{DEFINITIONS}\n"
        ))
    }

    fn client_of(ty: &str, module: bool, exports: Vec<Export>) -> Client {
        Client {
            ty: ty.to_owned(),
            module,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports,
            options: None,
        }
    }

    fn arm(export: &Export) -> String {
        call_arm(
            &definitions(),
            "svc",
            &client_of("Things", false, vec![]),
            export,
        )
        .expect("an arm")
    }

    fn refusal(export: &Export) -> String {
        let refused = call_arm(
            &definitions(),
            "svc",
            &client_of("Things", false, vec![]),
            export,
        )
        .expect_err("refused");
        format!("{refused:#}")
    }

    fn sdk_error() -> ErrorRef {
        ErrorRef::Sdk
    }

    #[test]
    fn every_parameter_is_read_back_as_the_wrapper_takes_it_required_ones_first() {
        let export = export_of(
            "get",
            &["id", "limit", "tags", "sizes", "blob", "serial", "parts"],
            message("Args"),
            Return::Unit,
        );
        assert_eq!(
            arm(&export),
            "        \"svc__Things__get\" -> t.v1.T.Args.parseFrom(c.args).let { a -> cl<Things>(c).get(a.id, a.tagsList, a.sizesList.map { it.toUInt() }, a.blob.toByteArray(), a.serial.toULong(), a.partsList.map { it.toByteArray() }, if (a.hasLimit()) a.limit.toUInt() else null, trace = trace(c.ctx)); unit() }\n"
        );
    }

    #[test]
    fn a_sync_method_takes_no_call_context_and_a_function_no_client() {
        let sync = Export {
            sync: true,
            ..export_of(
                "one",
                &["id"],
                message("One"),
                Return::Value(message("One")),
            )
        };
        assert_eq!(
            arm(&sync),
            "        \"svc__Things__one\" -> t.v1.T.One.parseFrom(c.args).let { a -> ok(cl<Things>(c).one(a.id)) }\n"
        );
        let function = Export {
            sync: true,
            shape: Shape::Function,
            ..export_of(
                "one",
                &["id"],
                message("One"),
                Return::Value(message("One")),
            )
        };
        assert_eq!(
            arm(&function),
            "        \"svc__Things__one\" -> t.v1.T.One.parseFrom(c.args).let { a -> ok(one(a.id)) }\n"
        );
    }

    #[test]
    fn an_export_with_no_parameter_has_no_args_to_decode() {
        let constant = Export {
            sync: true,
            shape: Shape::Constant,
            ..export_of(
                "MAX",
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::UInt32)),
            )
        };
        assert_eq!(
            arm(&constant),
            "        \"svc__Things__MAX\" -> ok(com.google.protobuf.UInt32Value.of(max().toInt()))\n"
        );
    }

    #[test]
    fn a_call_that_answers_no_value_runs_before_its_report() {
        let unit = export_of("ping", &[], Wire::Empty, Return::Unit);
        assert_eq!(
            arm(&unit),
            "        \"svc__Things__ping\" -> { cl<Things>(c).ping(trace = trace(c.ctx)); unit() }\n"
        );
        let empty = export_of(
            "ping",
            &[],
            Wire::Empty,
            Return::Result {
                ok: Wire::Empty,
                error: sdk_error(),
            },
        );
        assert_eq!(
            arm(&empty),
            "        \"svc__Things__ping\" -> { cl<Things>(c).ping(trace = trace(c.ctx)); ok(com.google.protobuf.Empty.getDefaultInstance()) }\n"
        );
    }

    #[test]
    fn a_scalar_is_wrapped_in_the_message_the_harness_decodes() {
        for (wrapper, expected) in [
            (Wrapper::Bool, "com.google.protobuf.BoolValue.of(v)"),
            (Wrapper::Int32, "com.google.protobuf.Int32Value.of(v)"),
            (
                Wrapper::UInt32,
                "com.google.protobuf.UInt32Value.of(v.toInt())",
            ),
            (Wrapper::Int64, "com.google.protobuf.Int64Value.of(v)"),
            (
                Wrapper::UInt64,
                "com.google.protobuf.UInt64Value.of(v.toLong())",
            ),
            (Wrapper::Double, "com.google.protobuf.DoubleValue.of(v)"),
            (Wrapper::String, "com.google.protobuf.StringValue.of(v)"),
            (
                Wrapper::Bytes,
                "com.google.protobuf.BytesValue.of(com.google.protobuf.ByteString.copyFrom(v))",
            ),
            (Wrapper::Timestamp, "v"),
            (Wrapper::Duration, "v"),
        ] {
            assert_eq!(
                message_expr(&Wire::Wrapper(wrapper), "v").as_deref(),
                Some(expected)
            );
        }
        assert_eq!(message_expr(&message("One"), "v").as_deref(), Some("v"));
        assert_eq!(message_expr(&Wire::Empty, "v"), None);
    }

    #[test]
    fn a_list_stays_the_wrappers_list_call_and_a_batch_or_stream_registers_its_encoder() {
        let handle = |method: &str, kind, item| {
            export_of(
                method,
                &["id"],
                message("One"),
                Return::Handle { kind, item },
            )
        };
        let prefix = "t.v1.T.One.parseFrom(c.args).let { a -> ";
        for (method, kind, item, body) in [
            (
                "page",
                HandleKind::List,
                message("Item"),
                "walk(cl<Things>(c).page(a.id, prefetch = prefetch(c.ctx), trace = trace(c.ctx)))",
            ),
            (
                "batch",
                HandleKind::Batch,
                message("Item"),
                "handle(cl<Things>(c).batch(a.id, trace = trace(c.ctx))) { chunk(it) }",
            ),
            (
                "watch",
                HandleKind::Stream,
                message("Item"),
                "handle(cl<Things>(c).watch(a.id, trace = trace(c.ctx))) { it.toByteArray() }",
            ),
            (
                "count",
                HandleKind::Stream,
                Wire::Wrapper(Wrapper::UInt64),
                "handle(cl<Things>(c).count(a.id, trace = trace(c.ctx))) { com.google.protobuf.UInt64Value.of(it.toLong()).toByteArray() }",
            ),
        ] {
            assert_eq!(
                arm(&handle(method, kind, item)),
                format!("        \"svc__Things__{method}\" -> {prefix}{body} }}\n")
            );
        }
    }

    #[test]
    fn a_handle_of_something_the_wrapper_cannot_yield_is_refused() {
        let handle = |kind, item| {
            export_of(
                "walk",
                &["id"],
                message("One"),
                Return::Handle { kind, item },
            )
        };
        let list = refusal(&handle(HandleKind::List, Wire::Wrapper(Wrapper::Bool)));
        assert!(
            list.contains("a list or batch yields a generated message"),
            "{list}"
        );
        let batch = refusal(&handle(HandleKind::Batch, Wire::Empty));
        assert!(batch.contains("a list or batch yields"), "{batch}");
        let stream = refusal(&handle(HandleKind::Stream, Wire::Empty));
        assert!(stream.contains("a stream yields a value"), "{stream}");
    }

    #[test]
    fn parameters_the_args_message_does_not_declare_are_refused() {
        let refused = refusal(&export_of(
            "get",
            &["missing"],
            message("Args"),
            Return::Unit,
        ));
        assert!(refused.contains("the message declares fields"), "{refused}");
    }

    #[test]
    fn an_unspellable_export_name_is_refused() {
        let refused = refusal(&export_of("a__b", &[], Wire::Empty, Return::Unit));
        assert!(refused.contains("a__b"), "{refused}");
    }

    #[test]
    fn a_client_with_options_parses_them_from_the_open_command() {
        let mut client = client_of("ThingsClient", false, vec![]);
        assert_eq!(
            open_arm(&definitions(), "Svc", &client).expect("an arm"),
            "        \"ThingsClient\" -> client(SvcSdk(o.baseUrl, Forward(host(o))).thingsClient)\n"
        );
        client.options = Some(ProtoRef {
            path: "t::Opts".to_owned(),
            full_name: "t.v1.Opts".to_owned(),
        });
        assert_eq!(
            open_arm(&definitions(), "Svc", &client).expect("an arm"),
            "        \"ThingsClient\" -> client(SvcSdk(o.baseUrl, Forward(host(o)), options = t.v1.T.Opts.parseFrom(o.options).let { m -> SvcSdkOptions(x = m.x) }).thingsClient)\n"
        );
        client.options = Some(ProtoRef {
            path: "t::Gone".to_owned(),
            full_name: "t.v1.Gone".to_owned(),
        });
        assert!(open_arm(&definitions(), "Svc", &client).is_err());
    }

    #[test]
    fn the_sdk_arm_registers_every_opened_client_together_and_lacks_without_a_base() {
        let things = client_of("ThingsClient", false, vec![]);
        let more = client_of("MoreClient", false, vec![]);
        assert_eq!(
            sdk_arm("Svc", &[&things, &more]),
            "        \"SvcSdk\" -> SvcSdk(if (o.hasBaseUrl()) o.baseUrl else null, Forward(host(o))).let { s -> sdk(\"ThingsClient\" to s.thingsClient, \"MoreClient\" to s.moreClient) }\n"
        );
        assert_eq!(sdk_arm("Svc", &[]), "");
    }

    fn methods_of(exports: &[&str]) -> Methods {
        Methods {
            service: "svc-x".to_owned(),
            package: "p.q".to_owned(),
            exports: exports.iter().map(|e| (*e).to_owned()).collect(),
        }
    }

    fn model_of() -> Model {
        let statics = Export {
            sync: true,
            shape: Shape::Function,
            ..export_of(
                "one",
                &["id"],
                message("One"),
                Return::Value(message("One")),
            )
        };
        Model {
            errors: vec![],
            clients: vec![
                client_of(
                    "Things",
                    false,
                    vec![export_of("ping", &[], Wire::Empty, Return::Unit)],
                ),
                client_of("Statics", false, vec![statics.clone()]),
                client_of(
                    "Module",
                    true,
                    vec![Export {
                        method: "two".to_owned(),
                        ..statics
                    }],
                ),
            ],
        }
    }

    const EXPORTS: [&str; 3] = [
        "svc_x__Things__ping",
        "svc_x__Statics__one",
        "svc_x__Module__two",
    ];

    #[test]
    fn the_program_opens_each_client_with_methods_and_calls_every_export() {
        let text = render(
            &model_of(),
            &definitions(),
            &methods_of(&EXPORTS),
            "LicenseRef-Lane",
        )
        .expect("rendered");
        assert!(
            text.starts_with(
                "// SPDX-License-Identifier: LicenseRef-Lane\n// Generated by api-bones-sdk-gen lane kotlin; do not edit.\npackage p.q.lane\n\nimport p.q.*\n"
            ),
            "{text}"
        );
        assert!(text.contains("private fun failure(e: SvcXError)"));
        assert!(text.contains(".setPackage(\"p.q\")"));
        assert!(text.contains(
            "    private fun host(o: Wire.Open): FfiHost =\n        h.host(o.host.toULong()) ?: throw IllegalStateException(\"no host ${o.host} to open ${o.client} with\")\n"
        ));
        assert!(!text.contains("Forward(h.host("));
        assert!(text.contains("?: \"0.0.0\")"));
        assert!(text.contains(
            "listOf(\n    \"svc_x__Things__ping\",\n    \"svc_x__Statics__one\",\n    \"svc_x__Module__two\",\n)"
        ));
        assert!(text.contains(
            "        \"Things\" -> client(SvcXSdk(o.baseUrl, Forward(host(o))).things)\n        \"SvcXSdk\" -> SvcXSdk(if (o.hasBaseUrl()) o.baseUrl else null, Forward(host(o))).let { s -> sdk(\"Things\" to s.things) }\n        else -> unsupported(\"open ${o.client}\")"
        ));
        for export in EXPORTS {
            assert_eq!(
                text.matches(&format!("\"{export}\" ->")).count(),
                1,
                "{export}"
            );
        }
        assert!(!text.contains("\"Statics\" ->"));
        assert!(!text.contains("\"Module\" ->"));
        for placeholder in [
            "@HEADER@",
            "@LANE_PACKAGE@",
            "@WRAPPER@",
            "@ERROR@",
            "@VERSION@",
            "@EXPORTS@",
            "@OPEN@",
            "@CALL@",
        ] {
            assert!(!text.contains(placeholder), "{placeholder} is left");
        }
        assert!(text.ends_with("}\n"));
    }

    #[test]
    fn a_dispatch_that_disagrees_with_the_methods_document_is_refused() {
        let model = model_of();
        let stale = methods_of(&[
            "svc_x__Things__ping",
            "svc_x__Statics__one",
            "svc_x__Gone__x",
        ]);
        let refused = format!(
            "{:#}",
            render(&model, &definitions(), &stale, "L").expect_err("refused")
        );
        assert!(
            refused.contains("only the crate has [\"svc_x__Module__two\"]"),
            "{refused}"
        );
        assert!(
            refused.contains("only l2-methods.json has [\"svc_x__Gone__x\"]"),
            "{refused}"
        );
        let unspellable = Model {
            errors: vec![],
            clients: vec![client_of(
                "Things",
                false,
                vec![export_of("a__b", &[], Wire::Empty, Return::Unit)],
            )],
        };
        assert!(same_exports(&unspellable, &methods_of(&[])).is_err());
    }

    #[test]
    fn an_export_the_contract_cannot_call_fails_the_whole_program() {
        let model = Model {
            errors: vec![],
            clients: vec![client_of(
                "Things",
                false,
                vec![export_of(
                    "get",
                    &["missing"],
                    message("Args"),
                    Return::Unit,
                )],
            )],
        };
        let refused = render(
            &model,
            &definitions(),
            &methods_of(&["svc_x__Things__get"]),
            "L",
        );
        assert!(refused.is_err());
    }

    #[test]
    fn a_client_whose_options_the_contract_lacks_fails_the_open_arm() {
        let mut broken = client_of(
            "Things",
            false,
            vec![export_of("ping", &[], Wire::Empty, Return::Unit)],
        );
        broken.options = Some(ProtoRef {
            path: "t::Gone".to_owned(),
            full_name: "t.v1.Gone".to_owned(),
        });
        let model = Model {
            errors: vec![],
            clients: vec![broken],
        };
        assert!(
            render(
                &model,
                &definitions(),
                &methods_of(&["svc_x__Things__ping"]),
                "L"
            )
            .is_err()
        );
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("a file");
        path
    }

    #[test]
    fn the_methods_document_names_its_service_package_and_exports() {
        let dir = scratch("methods");
        let good = write(
            &dir,
            "good.json",
            r#"{"service":"svc","package":"p.q","methods":[{"export":"a"},{"export":"b"}]}"#,
        );
        let methods = read_methods(&good).expect("read");
        assert_eq!(
            (
                methods.service.as_str(),
                methods.package.as_str(),
                methods.exports
            ),
            ("svc", "p.q", vec!["a".to_owned(), "b".to_owned()])
        );
        for (name, text, says) in [
            ("missing.json", None, "cannot read"),
            ("text.json", Some("not json"), "is not JSON"),
            (
                "none.json",
                Some(r#"{"service":"s","package":"p"}"#),
                "no `methods` list",
            ),
            (
                "entry.json",
                Some(r#"{"service":"s","package":"p","methods":[{}]}"#),
                "no string `export`",
            ),
            (
                "service.json",
                Some(r#"{"package":"p","methods":[]}"#),
                "no string `service`",
            ),
            (
                "package.json",
                Some(r#"{"service":"s","methods":[]}"#),
                "no string `package`",
            ),
        ] {
            let path = match text {
                Some(text) => write(&dir, name, text),
                None => dir.join(name),
            };
            let refused = format!("{:#}", read_methods(&path).err().expect("refused"));
            assert!(refused.contains(says), "{name}: {refused}");
        }
    }

    #[test]
    fn differing_lines_are_listed_and_a_long_list_is_cut() {
        assert_eq!(differences("a\nb\nc\n", "a\nx\nc\n"), "line 2:\n- b\n+ x\n");
        assert_eq!(differences("a\n", "a\nb\n"), "line 2:\n+ b\n");
        assert_eq!(differences("a\nb\n", "a\n"), "line 2:\n- b\n");
        let long = (0..30)
            .map(|n| format!("{n}\n"))
            .collect::<Vec<_>>()
            .concat();
        let other = (0..30)
            .map(|n| format!("x{n}\n"))
            .collect::<Vec<_>>()
            .concat();
        let shown = differences(&long, &other);
        assert_eq!(shown.matches("line ").count(), SHOWN_DIFFERENCES);
        assert!(shown.ends_with("...\n"));
    }

    fn l2_args(name: &str, out: &Path, check: bool) -> LaneKotlinArgs {
        let lane = scratch(&format!("{name}-lane"));
        write(
            &lane,
            "Cargo.toml",
            "[package]\nname = \"lane\"\nlicense = \"LicenseRef-Lane\"\n",
        );
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        LaneKotlinArgs {
            krate: manifest.join("../tests/l2"),
            descriptor: descriptor_file(name),
            methods: manifest
                .join("../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json"),
            lane_crate: lane,
            out: out.to_owned(),
            check,
        }
    }

    #[test]
    fn the_file_written_is_the_file_checked_and_a_stale_one_fails() {
        let dir = scratch("run");
        let out = dir.join("nested/LaneDispatch.kt");
        run(&l2_args("run-write", &out, false)).expect("written");
        let text = std::fs::read_to_string(&out).expect("a file");
        assert!(text.starts_with("// SPDX-License-Identifier: LicenseRef-Lane\n"));
        assert!(text.contains("package com.brefwiz.apibones.testservice.lane\n"));
        run(&l2_args("run-check", &out, true)).expect("current");
        std::fs::write(&out, text.replace("\"await\"", "\"awaited\"")).expect("edited");
        let stale = format!(
            "{:#}",
            run(&l2_args("run-stale", &out, true)).expect_err("stale")
        );
        assert!(stale.contains("is out of date"), "{stale}");
        assert!(stale.contains("- "), "{stale}");
        assert!(stale.contains("+     \"await\","), "{stale}");
        let absent = dir.join("absent.kt");
        let refused = format!(
            "{:#}",
            run(&l2_args("run-absent", &absent, true)).expect_err("absent")
        );
        assert!(refused.contains("cannot read"), "{refused}");
    }

    #[test]
    fn the_test_service_dispatch_has_an_arm_for_each_of_its_eight_exports() {
        let model = api_bones_sdk_gen::features::read_model(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/l2"),
        )
        .expect("a model");
        let methods = read_methods(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json"),
        )
        .expect("methods");
        let text = render(&model, &contract(), &methods, "LicenseRef-Lane").expect("rendered");
        assert_eq!(methods.exports.len(), 8);
        for export in &methods.exports {
            assert_eq!(
                text.matches(&format!("\"{export}\" ->")).count(),
                1,
                "{export}"
            );
        }
    }

    #[test]
    fn the_fixed_text_answers_a_list_span_and_prefetch_and_ends_a_list_through_the_wrapper() {
        let text = render(
            &model_of(),
            &definitions(),
            &methods_of(&EXPORTS),
            "LicenseRef-Lane",
        )
        .expect("rendered");
        for line in [
            "    \"span\",\n",
            "private class Walk<T : MessageLite>(private val call: ListCall<T>) : Entry {",
            "override suspend fun next(): ByteArray? = call.next()?.encode()",
            "Wire.HandleOp.Kind.SPAN -> if (entry is Walk<*>) span(entry.span()) else unsupported(\"span\")",
            "Wire.HandleOp.Kind.PREFETCH -> if (entry is Walk<*>) {",
            "entry.withPrefetch(o.arg.toUInt())",
            "Wire.HandleOp.Kind.FIRST_PAGE -> if (entry is Walk<*>) item(entry.firstPage()) else unsupported(\"first page\")",
            "suspend fun firstPage(): ByteArray = call.firstPage().encode()",
            "override suspend fun drop() = call.close()",
            "CallTrace(c.traceparent, c.tracestate.ifEmpty { null })",
            "if (c.hasPrefetch()) c.prefetch.toUInt() else null",
        ] {
            assert!(text.contains(line), "{line}");
        }
        assert!(!text.contains("FfiCallCtx"));
    }

    #[test]
    fn the_test_service_dispatch_is_the_committed_file() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let model = api_bones_sdk_gen::features::read_model(&manifest.join("../tests/l2"))
            .expect("a model");
        let methods = read_methods(
            &manifest
                .join("../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json"),
        )
        .expect("methods");
        let text = render(
            &model,
            &contract(),
            &methods,
            "LicenseRef-Brefwiz-Proprietary",
        )
        .expect("rendered");
        assert_eq!(
            text,
            include_str!("../../tests/sdk-call/kotlin/LaneDispatch.kt")
        );
    }

    #[test]
    fn the_lane_crate_must_state_a_license() {
        let dir = scratch("unlicensed");
        let mut args = l2_args("unlicensed", &dir.join("out.kt"), false);
        args.lane_crate = dir;
        assert!(run(&args).is_err());
    }
}

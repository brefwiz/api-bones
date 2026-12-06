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

use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::anyhow;
use api_bones_sdk_model::{
    Client, Export, HandleKind, Input, Model, Return, Shape, Wire, Wrapper, export_name,
    typescript_name,
};

use crate::lane_common::{
    LaneArgs, Methods, ObjectRows, client_arms, gated_arm, header, listed, object_type,
};
use api_bones_sdk_gen::wrapper_common::{Contract, lower_first, service_pascal};
use api_bones_sdk_gen::wrapper_kotlin::{Arg, Conv, arg_of, args_of, item_class, message_class};
use api_bones_sdk_gen::wrapper_ts::WRAPPER_PLACEHOLDER_VERSION;

/// The fixed text of the program; the generated arms and names fill its `@`
/// placeholders.
const TEMPLATE: &str = include_str!("lane_kotlin.kt.tmpl");

#[derive(clap::Args)]
pub(crate) struct LaneKotlinArgs {
    #[command(flatten)]
    common: LaneArgs,
    /// The file descriptor set that declares every message the exports cross
    /// as; the Java class names of the arguments come from it
    #[arg(long)]
    descriptor: PathBuf,
}

/// Writes, or with `--check` verifies, the dispatch file described by `args`.
///
/// # Errors
///
/// A crate, descriptor set or methods document that cannot be read, a crate
/// whose exports differ from the document's, an export the contract cannot
/// spell, a stale file under `--check`, and an I/O error.
pub(crate) fn run(args: &LaneKotlinArgs) -> anyhow::Result<()> {
    let (model, methods, license) = args.common.load()?;
    let contract = Contract::read(&args.descriptor)?;
    let rows = args.common.object_rows(&model, "kotlin")?;
    let text = render(&model, &contract, &methods, &license, &rows)?;
    args.common.write("kotlin", &text)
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
    rows: &ObjectRows,
) -> anyhow::Result<String> {
    let service = service_pascal(&methods.service);
    let (open, calls) = client_arms(
        model,
        methods,
        false,
        |client| open_arm(contract, &service, client),
        |client, export| {
            gated_arm(
                contract,
                &methods.service,
                rows,
                client,
                export,
                unsupported_arm,
                call_arm,
            )
        },
        |opened| sdk_arm(&service, opened),
    )?;
    Ok(TEMPLATE
        .replace("@HEADER@", &header(license, "kotlin"))
        .replace("@LANE_PACKAGE@", &format!("{}.lane", methods.package))
        .replace("@WRAPPER@", &methods.package)
        .replace("@ERROR@", &format!("{service}Error"))
        .replace("@VERSION@", WRAPPER_PLACEHOLDER_VERSION)
        .replace(
            "@EXPORTS@",
            &listed(methods, "    ", |export, surface| {
                format!("\"{export}\" to \"{surface}\"")
            }),
        )
        .replace("@OPEN@", &open)
        .replace("@CALL@", &calls)
        .replace("@RELEASE@", &release_arms(model, rows))
        .replace("@GC@", &gc_statement(rows)))
}

/// The arm of `call` for an export whose object facet the members file does
/// not lock: the harness counts the report as red.
fn unsupported_arm(key: &str, facet: &str) -> String {
    format!("        \"{key}\" -> unsupported(\"object.{facet}\")\n")
}

/// The arms of the `when` of `release`: one per object type that calls the
/// member the `release` row locks. The object stays registered, so a later
/// call on it reaches the wrapper's own refusal. Without the row, or without
/// an object type, every release is `unsupported`.
fn release_arms(model: &Model, rows: &ObjectRows) -> String {
    let refused = "            else -> unsupported(\"object.release\")\n";
    let Some(release) = rows.method("release") else {
        return refused.to_owned();
    };
    if model.objects.is_empty() {
        return refused.to_owned();
    }
    let mut arms = String::new();
    for ty in &model.objects {
        let _ = writeln!(
            arms,
            "            is {ty} -> {{ opened.{release}(); unit() }}"
        );
    }
    arms.push_str("            else -> unsupported(\"object $id\")\n");
    arms
}

/// The statement of `gc` that reacts to a collection of objects: drop the
/// objects the lane holds when the `collect` row is locked, refuse otherwise.
fn gc_statement(rows: &ObjectRows) -> String {
    if rows.has("collect") {
        "        if (g.objects) forgetObjects()\n".to_owned()
    } else {
        "        if (g.objects) return unsupported(\"object.collect\")\n".to_owned()
    }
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
    if !arg.cases.is_empty() {
        let cases = arg.cases.iter().fold(String::new(), |mut cases, case| {
            let _ = write!(
                cases,
                "\"{}\" -> {}.{}({}); ",
                case.constant,
                arg.ty,
                case.member,
                read_arg(case)
            );
            cases
        });
        return format!(
            "when (a.{0}Case.name) {{ {cases}else -> throw IllegalArgumentException(\"the args set no `{0}`\") }}",
            arg.name
        );
    }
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
    // A parameter that crosses as an object is required: it is the next of the
    // objects the command carries, in declaration order.
    let (mut params, optional) = ordered_params(export, &args);
    params.extend(optional);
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
        if !export.sync && !client.object {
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
        Return::Object { .. } => (None, format!("obj({call})")),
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

/// The parameters of `export` as the arms pass them: the required ones
/// (objects among them, in declaration order), then the optional ones.
fn ordered_params(export: &Export, args: &[Arg]) -> (Vec<String>, Vec<String>) {
    let (mut required, mut optional) = (Vec::new(), Vec::new());
    let mut taken = 0;
    match &export.input {
        Input::Fields(params) => {
            for param in params {
                if param.object {
                    required.push(format!("ob<{}>(c, {taken})", object_type(&param.ty)));
                    taken += 1;
                } else if let Some(arg) = args.iter().find(|arg| arg.slot == param.json_name()) {
                    let side = if arg.optional {
                        &mut optional
                    } else {
                        &mut required
                    };
                    side.push(read_arg(arg));
                }
            }
        }
        Input::Message(_) => {
            for arg in args {
                let side = if arg.optional {
                    &mut optional
                } else {
                    &mut required
                };
                side.push(read_arg(arg));
            }
        }
    }
    (required, optional)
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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::lane_common::lane_testkit::{as_object, object_param, same_widget};
    use crate::lane_common::{read_methods, same_exports};
    use crate::wrapper_common::testkit::{
        compile, contract, descriptor_file, export_of, message_wire as message, param_of, scratch,
    };
    use api_bones_sdk_model::{ErrorRef, ProtoRef};
    use std::path::Path;

    const DEFINITIONS: &str = "message Args { string id = 1; optional uint32 limit = 2; repeated string tags = 3; repeated uint32 sizes = 4; bytes blob = 5; uint64 serial = 6; repeated bytes parts = 7; }\n\
         message Opts { string x = 1; }\n\
         message Item { string id = 1; }\n\
         message One { string id = 1; }\n\
         message Pick { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } }";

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
            object: false,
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

    fn object_client(ty: &str) -> Client {
        as_object(client_of(ty, false, vec![]))
    }

    fn object_arm(client: &Client, export: &Export) -> String {
        call_arm(&definitions(), "svc", client, export).expect("an arm")
    }

    fn widget_view() -> Return {
        Return::Object {
            name: "WidgetView".to_owned(),
            error: Some(sdk_error()),
        }
    }

    #[test]
    fn an_export_that_makes_an_object_keeps_it() {
        let open = export_of("open_view", &[], Wire::Empty, widget_view());
        assert_eq!(
            object_arm(&client_of("Things", false, vec![]), &open),
            "        \"svc__Things__open_view\" -> obj(cl<Things>(c).openView(trace = trace(c.ctx)))\n"
        );
    }

    #[test]
    fn a_method_of_an_object_runs_on_the_object_the_call_names_without_a_trace() {
        let reload = export_of("reload", &[], Wire::Empty, widget_view());
        assert_eq!(
            object_arm(&object_client("WidgetView"), &reload),
            "        \"svc__WidgetView__reload\" -> obj(cl<WidgetView>(c).reload())\n"
        );
        let name = Export {
            sync: true,
            ..export_of(
                "name",
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::String)),
            )
        };
        assert_eq!(
            object_arm(&object_client("WidgetView"), &name),
            "        \"svc__WidgetView__name\" -> ok(com.google.protobuf.StringValue.of(cl<WidgetView>(c).name()))\n"
        );
    }

    #[test]
    fn objects_an_export_takes_are_the_objects_of_the_command_in_declaration_order() {
        let same = same_widget();
        assert_eq!(
            object_arm(&client_of("Things", false, vec![]), &same),
            "        \"svc__Things__same_widget\" -> ok(com.google.protobuf.BoolValue.of(cl<Things>(c).sameWidget(ob<WidgetView>(c, 0), ob<WidgetView>(c, 1))))\n"
        );
        let mut mixed = Export {
            args: message("One"),
            ..same
        };
        mixed.input = Input::Fields(vec![param_of("id"), object_param("a")]);
        let text = object_arm(&client_of("Things", false, vec![]), &mixed);
        assert!(
            text.contains("t.v1.T.One.parseFrom(c.args).let { a -> ")
                && text.contains(".sameWidget(a.id, ob<WidgetView>(c, 0))"),
            "{text}"
        );
    }

    #[test]
    fn an_object_facet_the_members_file_does_not_lock_renders_unsupported() {
        let open = export_of("open_view", &[], Wire::Empty, widget_view());
        let client = client_of("Things", false, vec![]);
        assert_eq!(
            gated_arm(
                &definitions(),
                "svc",
                &ObjectRows::default(),
                &client,
                &open,
                unsupported_arm,
                call_arm
            )
            .expect("an arm"),
            "        \"svc__Things__open_view\" -> unsupported(\"object.open_view\")\n"
        );
        // An export with no object in it is never gated.
        let plain = Export {
            sync: true,
            ..export_of("ping", &[], Wire::Empty, Return::Unit)
        };
        assert!(
            gated_arm(
                &definitions(),
                "svc",
                &ObjectRows::default(),
                &client,
                &plain,
                unsupported_arm,
                call_arm
            )
            .expect("an arm")
            .contains("cl<Things>(c).ping()")
        );
    }

    #[test]
    fn a_release_calls_the_member_the_row_locks_and_without_the_row_is_unsupported() {
        let model = Model::from_source(
            "#[client(object)]\npub struct WidgetView;\n#[client(object)]\npub struct Label;",
        )
        .expect("a model");
        let members = crate::native_tests::members::Members::parse(
            "schema = \"bones.sdk.members.v1\"\nsurface = \"sdk-object\"\ntargets = [\"kotlin\"]\n\
             [kotlin.\"object.release\"]\nmember = \"close()\"\nsig = \"x\"\nsrc = \"C1\"\n\
             [kotlin.\"object.collect\"]\nmember = \"Cleaner\"\nsig = \"x\"\nsrc = \"C1\"\n",
        )
        .expect("members");
        let rows = ObjectRows::of(&members, "kotlin");
        assert_eq!(
            release_arms(&model, &rows),
            "            is WidgetView -> { opened.close(); unit() }\n            is Label -> { opened.close(); unit() }\n            else -> unsupported(\"object $id\")\n"
        );
        let refused = "            else -> unsupported(\"object.release\")\n";
        assert_eq!(release_arms(&model, &ObjectRows::default()), refused);
        assert_eq!(release_arms(&Model::default(), &rows), refused);
        assert_eq!(
            gc_statement(&rows),
            "        if (g.objects) forgetObjects()\n"
        );
        assert_eq!(
            gc_statement(&ObjectRows::default()),
            "        if (g.objects) return unsupported(\"object.collect\")\n"
        );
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
    fn a_oneof_is_read_back_as_the_sealed_class_case_the_args_set() {
        let export = export_of(
            "pick",
            &["id", "delegation_id", "serial"],
            message("Pick"),
            Return::Unit,
        );
        assert_eq!(
            arm(&export),
            "        \"svc__Things__pick\" -> t.v1.T.Pick.parseFrom(c.args).let { a -> cl<Things>(c).pick(a.id, when (a.grantTargetCase.name) { \"DELEGATION_ID\" -> PickGrantTarget.DelegationId(a.delegationId); \"SERIAL\" -> PickGrantTarget.Serial(a.serial.toULong()); else -> throw IllegalArgumentException(\"the args set no `grantTarget`\") }, trace = trace(c.ctx)); unit() }\n"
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
            exports: exports
                .iter()
                .map(|e| ((*e).to_owned(), "sdk-call".to_owned()))
                .collect(),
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
            objects: vec![],
            credential_objects: vec![],
            hosts: vec![],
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
            &ObjectRows::default(),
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
        assert!(text.contains(".addAllExports(EXPORTS.map { it.first })"));
        assert!(text.contains(
            "listOf(\n    \"svc_x__Things__ping\" to \"sdk-call\",\n    \"svc_x__Statics__one\" to \"sdk-call\",\n    \"svc_x__Module__two\" to \"sdk-call\",\n)"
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
            render(&model, &definitions(), &stale, "L", &ObjectRows::default())
                .expect_err("refused")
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
            objects: vec![],
            credential_objects: vec![],
            hosts: vec![],
            clients: vec![client_of(
                "Things",
                false,
                vec![export_of("a__b", &[], Wire::Empty, Return::Unit)],
            )],
        };
        assert!(same_exports(&unspellable, &methods_of(&[])).is_err());
    }

    #[test]
    fn a_synchronous_method_is_an_export_the_methods_document_lists() {
        let name = Export {
            sync: true,
            ..export_of("name", &[], Wire::Empty, Return::Unit)
        };
        let model = Model {
            errors: vec![],
            objects: vec![],
            credential_objects: vec![],
            hosts: vec![],
            clients: vec![client_of("Things", false, vec![name])],
        };
        same_exports(&model, &methods_of(&["svc_x__Things__name"]))
            .expect("a sync method is listed");
        assert!(same_exports(&model, &methods_of(&[])).is_err());
    }

    #[test]
    fn an_export_the_contract_cannot_call_fails_the_whole_program() {
        let model = Model {
            errors: vec![],
            objects: vec![],
            credential_objects: vec![],
            hosts: vec![],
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
            &ObjectRows::default(),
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
            objects: vec![],
            credential_objects: vec![],
            hosts: vec![],
            clients: vec![broken],
        };
        assert!(
            render(
                &model,
                &definitions(),
                &methods_of(&["svc_x__Things__ping"]),
                "L",
                &ObjectRows::default()
            )
            .is_err()
        );
    }

    /// The object facets the object members file locks for Kotlin, as the
    /// command reads them.
    fn locked_rows() -> ObjectRows {
        let members = crate::native_tests::members::Members::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/sdkspec-sdk-object.members.toml"),
        )
        .expect("the object members");
        ObjectRows::of(&members, "kotlin")
    }

    fn l2_args(name: &str, out: &Path, check: bool) -> LaneKotlinArgs {
        let lane = scratch(&format!("{name}-lane"));
        std::fs::write(
            lane.join("Cargo.toml"),
            "[package]\nname = \"lane\"\nlicense = \"LicenseRef-Lane\"\n",
        )
        .expect("a manifest");
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        LaneKotlinArgs {
            common: LaneArgs {
                krate: manifest.join("../tests/l2"),
                methods: manifest.join(
                    "../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json",
                ),
                lane_crate: lane,
                out: out.to_owned(),
                check,
                object_members: manifest.join("../docs/sdkspec-sdk-object.members.toml"),
            },
            descriptor: descriptor_file(name),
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
    }

    #[test]
    fn the_test_service_dispatch_has_an_arm_for_each_export_of_the_surfaces_the_wrapper_lists() {
        let model = api_bones_sdk_gen::features::read_model(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/l2"),
        )
        .expect("a model");
        let methods = read_methods(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/l2-methods.golden.json"),
        )
        .expect("methods");
        let model = methods.scope(&model).expect("a scoped model");
        let text = render(
            &model,
            &contract(),
            &methods,
            "LicenseRef-Lane",
            &locked_rows(),
        )
        .expect("rendered");
        let carried = model
            .clients
            .iter()
            .flat_map(|client| &client.exports)
            .count();
        assert!(carried > 0, "the scoped crate has no export");
        assert_eq!(methods.exports.len(), carried);
        for (export, _) in &methods.exports {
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
            &ObjectRows::default(),
        )
        .expect("rendered");
        for line in [
            "    \"span\",\n",
            "private class Walk<T : MessageLite>(private val call: ListCall<T>) : Entry {",
            "override suspend fun next(): ByteArray? = call.next()?.encode()",
            "Wire.HandleOp.Kind.KIND_SPAN -> if (entry is Walk<*>) span(entry.span()) else unsupported(\"span\")",
            "Wire.HandleOp.Kind.KIND_PREFETCH -> if (entry is Walk<*>) {",
            "entry.withPrefetch(o.arg.toUInt())",
            "Wire.HandleOp.Kind.KIND_FIRST_PAGE -> if (entry is Walk<*>) item(entry.firstPage()) else unsupported(\"first page\")",
            "suspend fun firstPage(): ByteArray = call.firstPage().encode()",
            "override suspend fun drop() = call.close()",
            "CallTrace(c.traceparent.ifEmpty { null }, c.tracestate.ifEmpty { null }, c.baggage.ifEmpty { null })",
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
        let model = methods.scope(&model).expect("a scoped model");
        let text = render(
            &model,
            &contract(),
            &methods,
            "LicenseRef-Brefwiz-Proprietary",
            &locked_rows(),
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
        args.common.lane_crate = dir;
        assert!(run(&args).is_err());
    }
}

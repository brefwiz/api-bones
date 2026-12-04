// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `lane typescript`: the Node program that runs the commands of the test lane
//! harness against the TypeScript wrapper of a Layer 2 crate.
//!
//! The program is one file, `LaneDispatch.ts`. Its client opens and export
//! calls are generated as `switch` arms from the crate's `#[client]` items and
//! the `l2-methods.json` the wrapper wrote; everything else, the glue that
//! forwards the host, is fixed text (`lane_typescript.ts.tmpl`). The names the
//! arms spell are the wrapper's: the member of a method is `typescript_name`,
//! the member a client is opened as is its type with the first letter lowered,
//! and a schema is `wrapper_ts::schema_name`. The file names no export that is
//! not in `l2-methods.json` and omits none. It is MIT, like the TypeScript
//! support files it imports.
//!
//! Placeholders of the template: `@HEADER@`, `@WRAPPER@` (the package),
//! `@EXPORTS@` (the export and surface pairs of `l2-methods.json`), `@OPEN@`
//! (one arm per client with methods and one for the whole SDK), `@CALL@` (one
//! arm per export), `@RELEASE@` (the method that releases an object), `@GC@`
//! (the statement of a collection that drops the objects the lane holds) and the
//! `@GUARD_*@` fragments of the request guards, empty without a guard package.
//!
//! The wrapper is a module instance the program replaces on its hello and on
//! every reset (`let W`, imported through `freshInstance` of
//! `@brefwiz/fresh-instance`), so the
//! arms spell a value of the wrapper as `W.<name>` and a type of it as
//! `Pkg.<name>`, the type-only import of the same package.
//!
//! The object ops lower through the members file of the object surfaces: an
//! object is kept under an id like a client, a call names the object a method
//! runs on in `client` and the objects an export takes in `objects`, a release
//! is a handle op and a collection is a `gc` that drops the objects first. An
//! object facet the file does not lock for `typescript` is `unsupported`, which
//! fails the lane; the lane never invents a member.

use std::fmt::Write as _;

use anyhow::ensure;
use api_bones_sdk_model::{
    Client, Export, HandleKind, Input, Model, Return, Shape, Wire, Wrapper, export_name,
    typescript_name,
};

use api_bones_sdk_gen::wrapper_common::{Contract, lower_first, service_pascal};
use api_bones_sdk_gen::wrapper_ts::{bound_params, oneof_params, schema_name};
use std::path::PathBuf;

use crate::lane_common::{
    LaneArgs, Methods, ObjectRows, client_arms, gated_arm, header, listed, object_type,
};

use crate::lane_guard::{self, Fragments, GuardPackage};

/// The fixed text of the program; the generated tables and names fill its `@`
/// placeholders.
const TEMPLATE: &str = include_str!("lane_typescript.ts.tmpl");

/// The license the program states.
const LICENSE: &str = "MIT";

#[derive(clap::Args)]
pub(crate) struct LaneTypescriptArgs {
    #[command(flatten)]
    common: LaneArgs,
    /// The file descriptor set that declares every message the exports cross
    /// as; an export that takes its args message whole is called by the
    /// message's fields
    #[arg(long)]
    descriptor: PathBuf,
    /// The npm package that exports the guard factories the descriptor set
    /// names with `bones.v1.guard_factory`
    #[arg(long, requires = "guard_surface")]
    guard_package: Option<String>,
    /// The surface that names the factories of the guard package
    #[arg(long, requires = "guard_package")]
    guard_surface: Option<String>,
}

/// Writes, or with `--check` verifies, the dispatch file described by `args`.
///
/// # Errors
///
/// A crate, descriptor set or methods document that cannot be read, a crate
/// whose exports differ from the document's, an export the contract cannot
/// spell, a stale file under `--check`, and an I/O error.
pub(crate) fn run(args: &LaneTypescriptArgs) -> anyhow::Result<()> {
    let (model, methods, _) = args.common.load()?;
    let contract = Contract::read(&args.descriptor)?;
    let rows = args.common.object_rows(&model, "typescript")?;
    let package = args
        .guard_package
        .as_deref()
        .zip(args.guard_surface.as_deref())
        .map(|(package, surface)| GuardPackage { package, surface });
    let guards = lane_guard::fragments(&contract, package.as_ref(), schema)?;
    args.common.write(
        "typescript",
        &render(&model, &contract, &methods, &rows, &guards)?,
    )
}

/// The text of `LaneDispatch.ts`.
///
/// # Errors
///
/// A crate and a methods document that list different exports, and an export
/// the dispatch cannot spell as a call.
fn render(
    model: &Model,
    contract: &Contract,
    methods: &Methods,
    rows: &ObjectRows,
    guards: &Fragments,
) -> anyhow::Result<String> {
    let service = service_pascal(&methods.service);
    let (open, calls) = client_arms(
        model,
        methods,
        |client| Ok(open_arm(&service, client)),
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
        .replace("@HEADER@", &header(LICENSE, "typescript"))
        .replace("@GUARD_IMPORTS@", &guards.imports)
        .replace("@GUARD_HOST@", &guards.host)
        .replace("@GUARD_METHOD@", &guards.method)
        .replace("@GUARD_CASE@", &guards.case)
        .replace("@GUARD_HELLO@", &guards.hello)
        .replace("@WRAPPER@", &methods.package)
        .replace(
            "@EXPORTS@",
            &listed(methods, "  ", |export, surface| {
                format!("[\"{export}\", \"{surface}\"]")
            }),
        )
        .replace("@OPEN@", &open)
        .replace("@CALL@", &calls)
        .replace("@RELEASE@", &release_method(model, rows))
        .replace("@GC@", &gc_statement(rows)))
}

/// The arm of `call` for an export whose object facet the members file does
/// not lock: the harness counts the report as red.
fn unsupported_arm(key: &str, facet: &str) -> String {
    format!("      case \"{key}\": {{\n        return unsupported(\"object.{facet}\");\n      }}\n")
}

/// The method of `Lane` that releases the object an id names, by the member the
/// `release` row locks. The object stays registered, so a later call on it
/// reaches the wrapper's own refusal. Without the row, or without an object
/// type, every release is `unsupported`.
fn release_method(model: &Model, rows: &ObjectRows) -> String {
    let refused =
        "  release(_id: bigint): Outcome {\n    return unsupported(\"object.release\");\n  }\n";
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
            "    if (object instanceof W.{ty}) {{\n      object.{release}();\n      return unit();\n    }}"
        );
    }
    format!(
        "  /** Releases an object at once; a second release is the wrapper's no-op. */\n  release(id: bigint): Outcome {{\n    const found = this.#objects.has(id) ? this.#clients.get(id) : undefined;\n    if (found === undefined) return unsupported(`object ${{id}}`);\n    const object = found.client;\n{arms}    return unsupported(`object ${{id}}`);\n  }}\n"
    )
}

/// The statement of `gc` that reacts to a collection of objects: drop the
/// objects the lane holds when the `collect` row is locked, refuse otherwise.
fn gc_statement(rows: &ObjectRows) -> String {
    if rows.has("collect") {
        "    if (g.objects) this.forgetObjects();\n".to_owned()
    } else {
        "    if (g.objects) return unsupported(\"object.collect\");\n".to_owned()
    }
}

/// The expression of the schema of the message `full_name`: the protobuf-es
/// well-known types are `wkt`, every other message is the wrapper's export.
fn schema(full_name: &str) -> String {
    match full_name.strip_prefix("google.protobuf.") {
        Some(own) => format!("wkt.{own}Schema"),
        None => format!("W.{}", schema_name(full_name)),
    }
}

/// The entry function of the wrapper, which opens every client of the service.
fn entry(service: &str) -> String {
    format!("W.{}Sdk", lower_first(service))
}

/// The arm of `open` that builds `client` through the entry and keeps the one
/// client, with the options its open command carries.
fn open_arm(service: &str, client: &Client) -> String {
    let options = client.options.as_ref().map_or_else(String::new, |options| {
        format!(", ...fromBinary({}, o.options)", schema(&options.full_name))
    });
    format!(
        "      case \"{ty}\":\n        return this.keep(o, (await this.build(o, (s, b) => {entry}(s, {{ ...b{options} }}))).{member});\n",
        ty = client.ty,
        entry = entry(service),
        member = lower_first(&client.ty)
    )
}

/// The arm of `open` that builds the whole SDK and keeps `clients` together.
/// An open that carries no base address passes none to the wrapper; Rust
/// decides the refusal, the lane never invents an address.
fn sdk_arm(service: &str, clients: &[&Client]) -> String {
    if clients.is_empty() {
        return String::new();
    }
    let kept = clients
        .iter()
        .map(|client| format!("{}: s.{}", client.ty, lower_first(&client.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "      case \"{service}Sdk\": {{\n        const s = await this.build(o, (session, b) => {}(session, b));\n        return this.keepAll(o, {{ {kept} }});\n      }}\n",
        entry(service)
    )
}

/// The TypeScript expression that wraps the value `call` of `wire` for the
/// report: its message bytes, or a bare unit for no value.
fn answer(wire: &Wire, call: &str) -> String {
    let name = schema(wire.full_name());
    match wire {
        Wire::Empty => format!("{call};\n        return unit();"),
        Wire::Wrapper(Wrapper::Timestamp | Wrapper::Duration) | Wire::Message(_) => {
            format!("return ok(toBinary({name}, {call}));")
        }
        Wire::Wrapper(_) => {
            format!("return ok(toBinary({name}, create({name}, {{ value: {call} }})));")
        }
    }
}

/// One parameter of an export as the arm passes it.
enum Slot {
    /// A field of the args message: its name and whether it is optional.
    Data(String, bool),
    /// A oneof of the args message, by its parameter name.
    Oneof(String),
    /// An object the command carries, by its type.
    Object(String),
}

/// The arguments the arm passes: the positional ones, then the options object
/// when it holds anything.
fn call_values(export: &Export, params: &[Slot]) -> String {
    let list = matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::List,
            ..
        }
    );
    let mut values: Vec<String> = Vec::new();
    let mut options: Vec<String> = Vec::new();
    let mut taken = 0;
    for slot in params {
        let (name, optional) = match slot {
            Slot::Object(ty) => {
                values.push(format!("this.ob<Pkg.{ty}>(c, {taken})"));
                taken += 1;
                continue;
            }
            Slot::Oneof(name) => {
                values.push(format!(
                    "a.{name} as Extract<typeof a.{name}, {{ case: string }}>"
                ));
                continue;
            }
            Slot::Data(name, optional) => (name, optional),
        };
        if list && name == "pageSize" {
            options.insert(0, "...this.lo(c, a.pageSize)".to_owned());
        } else if *optional {
            options.push(format!(
                "...(a.{name} === undefined ? {{}} : {{ {name}: a.{name} }})"
            ));
        } else {
            values.push(format!("a.{name}"));
        }
    }
    if list && options.is_empty() {
        options.push("...this.lo(c)".to_owned());
    }
    let awaited =
        !export.sync && matches!(export.ret, Return::Result { .. } | Return::Object { .. });
    if awaited {
        options.push("signal".to_owned());
    }
    if !options.is_empty() {
        values.push(format!("{{ {} }}", options.join(", ")));
    }
    values.join(", ")
}

/// The arm of `call` that runs `export`: it decodes the args message, passes
/// the parameters positionally and the optional ones, and the page size of a
/// list, in the options object after them, as `wrapper typescript` declares
/// them, and reports what the wrapper returns. An export the arm awaits also
/// takes the `signal` of the command in that object, so an abandonment reaches
/// the wrapper; a handle is cancelled by its own op. The trace the call
/// continues is the one `call` has already entered.
///
/// # Errors
///
/// An export the contract cannot spell, and one whose args message the
/// descriptor set lacks or does not match its parameters.
fn call_arm(
    contract: &Contract,
    service: &str,
    client: &Client,
    export: &Export,
) -> anyhow::Result<String> {
    let key = export_name(service, &client.ty, &export.method)?;
    ensure!(
        export.shape == Shape::Method || export.sync,
        "{key} is a function that is not synchronous"
    );
    // An export that takes its args message whole is called by the message's
    // fields, as the wrapper spreads it into parameters.
    // A parameter that crosses as an object is no field of the args message:
    // it is the next of the objects the command carries, in parameter order.
    let params: Vec<Slot> = match &export.input {
        Input::Fields(params) => params
            .iter()
            .map(|param| {
                if param.object {
                    Slot::Object(object_type(&param.ty).to_owned())
                } else {
                    Slot::Data(param.json_name(), param.ty.starts_with("Option"))
                }
            })
            .collect(),
        Input::Message(_) => bound_params(contract, export)?
            .into_iter()
            .map(|(name, optional)| Slot::Data(name, optional))
            .collect(),
    };
    let declares_oneof = contract
        .message(export.args.full_name())
        .is_ok_and(|message| message.oneofs().any(|oneof| !oneof.is_synthetic()));
    let oneofs = if declares_oneof {
        oneof_params(contract, export)?
    } else {
        Vec::new()
    };
    // The members of a oneof are one parameter, passed where the first stands.
    let params: Vec<Slot> = params
        .into_iter()
        .filter_map(|slot| {
            let Slot::Data(name, optional) = slot else {
                return Some(slot);
            };
            match oneofs.iter().find(|o| o.members.contains(&name)) {
                Some(oneof) if oneof.slot == name => Some(Slot::Oneof(oneof.name.clone())),
                Some(_) => None,
                None => Some(Slot::Data(name, optional)),
            }
        })
        .collect();
    let values = call_values(export, &params);
    let member = typescript_name(&export.method);
    let call = if export.shape == Shape::Method {
        format!("this.cl<Pkg.{}>(c).{member}({values})", client.ty)
    } else {
        format!("W.{member}({values})")
    };
    let body = match &export.ret {
        Return::Handle { kind, item } => {
            let (verb, item) = (
                match kind {
                    HandleKind::List => "walk",
                    HandleKind::Batch => "batch",
                    HandleKind::Stream => "stream",
                },
                schema(item.full_name()),
            );
            format!("return this.{verb}(c, {call}, {item});")
        }
        Return::Result { ok, .. } if !export.sync => answer(ok, &format!("await {call}")),
        Return::Result { ok: wire, .. } | Return::Value(wire) => answer(wire, &call),
        Return::Unit => answer(&Wire::Empty, &call),
        Return::Object { .. } if !export.sync => format!("return this.object(c, await {call});"),
        Return::Object { .. } => format!("return this.object(c, {call});"),
    };
    let decode = if params.iter().all(|slot| matches!(slot, Slot::Object(_))) {
        String::new()
    } else {
        format!(
            "        const a = fromBinary({}, c.args);\n",
            schema(export.args.full_name())
        )
    };
    Ok(format!(
        "      case \"{key}\": {{\n{decode}        {body}\n      }}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lane_common::lane_testkit::{as_object, object_param, same_widget};
    use crate::wrapper_common::testkit::{compile, export_of, message_wire as message, param_of};
    use api_bones_sdk_model::{ErrorRef, Param, ProtoRef};

    fn client_of(ty: &str, exports: Vec<Export>) -> Client {
        Client {
            ty: ty.to_owned(),
            module: false,
            object: false,
            surface: "sdk-call".to_owned(),
            proto: None,
            exports,
            options: None,
        }
    }

    fn definitions() -> Contract {
        compile(
            "syntax = \"proto3\";\npackage t.v1;\n\
             message Whole { string display_name = 1; optional uint32 limit = 2; uint64 serial = 3; }\n\
             message Other { string id = 1; }\n\
             message Pick { string id = 1; oneof grant_target { string delegation_id = 2; uint64 serial = 3; } }\n",
        )
    }

    fn arm(export: &Export) -> String {
        call_arm(&definitions(), "svc", &client_of("Things", vec![]), export).expect("an arm")
    }

    fn with_params(mut export: Export, params: Vec<Param>) -> Export {
        export.input = Input::Fields(params);
        export
    }

    fn optional(name: &str) -> Param {
        Param {
            ty: "Option < u32 >".to_owned(),
            ..param_of(name)
        }
    }

    #[test]
    fn a_call_decodes_its_args_and_passes_optional_parameters_in_the_options_object() {
        let export = with_params(
            export_of(
                "get_one",
                &[],
                message("GetOneArgs"),
                Return::Result {
                    ok: message("One"),
                    error: ErrorRef::Sdk,
                },
            ),
            vec![param_of("the_id"), optional("limit")],
        );
        assert_eq!(
            arm(&export),
            "      case \"svc__Things__get_one\": {\n        const a = fromBinary(W.GetOneArgsSchema, c.args);\n        return ok(toBinary(W.OneSchema, await this.cl<Pkg.Things>(c).getOne(a.theId, { ...(a.limit === undefined ? {} : { limit: a.limit }), signal })));\n      }\n"
        );
    }

    #[test]
    fn only_an_export_the_arm_awaits_takes_the_signal_of_the_command() {
        let result = || Return::Result {
            ok: message("One"),
            error: ErrorRef::Sdk,
        };
        let awaited = export_of("fetch", &[], Wire::Empty, result());
        assert!(arm(&awaited).contains("await this.cl<Pkg.Things>(c).fetch({ signal })"));
        let sync = Export {
            sync: true,
            ..export_of("peek", &[], Wire::Empty, result())
        };
        assert!(arm(&sync).contains("this.cl<Pkg.Things>(c).peek())"));
        let handle = export_of(
            "watch",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::Stream,
                item: message("Item"),
            },
        );
        assert!(arm(&handle).contains("this.cl<Pkg.Things>(c).watch(), "));
    }

    #[test]
    fn a_list_takes_its_page_size_through_the_lane_and_a_batch_or_stream_yields_its_item() {
        let handle = |method: &str, kind| {
            let export = export_of(
                method,
                &[],
                message("Args"),
                Return::Handle {
                    kind,
                    item: Wire::Wrapper(Wrapper::Timestamp),
                },
            );
            arm(&with_params(
                export,
                vec![param_of("page_size"), optional("x")],
            ))
        };
        let list = handle("all", HandleKind::List);
        assert!(
            list.contains(
                "return this.walk(c, this.cl<Pkg.Things>(c).all({ ...this.lo(c, a.pageSize), ...(a.x === undefined ? {} : { x: a.x }) }), wkt.TimestampSchema);"
            ),
            "{list}"
        );
        assert!(handle("many", HandleKind::Batch).contains("return this.batch(c, "));
        assert!(handle("watch", HandleKind::Stream).contains("a.pageSize, { ...(a.x"));
        let plain = export_of(
            "bare",
            &[],
            Wire::Empty,
            Return::Handle {
                kind: HandleKind::List,
                item: message("Item"),
            },
        );
        assert!(arm(&plain).contains(".bare({ ...this.lo(c) }), W.ItemSchema);"));
    }

    #[test]
    fn a_static_calls_the_wrapper_and_a_scalar_is_wrapped_for_the_report() {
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
            "      case \"svc__Things__MAX\": {\n        return ok(toBinary(wkt.UInt32ValueSchema, create(wkt.UInt32ValueSchema, { value: W.max() })));\n      }\n"
        );
        let unit = Export {
            sync: true,
            ..export_of("ping", &[], Wire::Empty, Return::Unit)
        };
        assert!(arm(&unit).contains("this.cl<Pkg.Things>(c).ping();\n        return unit();"));
    }

    #[test]
    fn an_export_that_takes_its_message_whole_is_called_by_the_fields_of_the_message() {
        let mut whole = export_of("echo", &[], message("Whole"), Return::Unit);
        whole.input = Input::Message(param_of("request"));
        assert_eq!(
            arm(&whole),
            "      case \"svc__Things__echo\": {\n        const a = fromBinary(W.WholeSchema, c.args);\n        this.cl<Pkg.Things>(c).echo(a.displayName, a.serial, { ...(a.limit === undefined ? {} : { limit: a.limit }) });\n        return unit();\n      }\n"
        );
    }

    #[test]
    fn a_oneof_is_passed_as_one_argument_where_its_first_member_stands() {
        let arm = arm(&export_of(
            "pick",
            &["id", "delegation_id", "serial"],
            message("Pick"),
            Return::Unit,
        ));
        assert!(
            arm.contains(
                ".pick(a.id, a.grantTarget as Extract<typeof a.grantTarget, { case: string }>)"
            ),
            "{arm}"
        );
    }

    #[test]
    fn a_message_taken_whole_that_the_descriptor_set_lacks_is_refused() {
        let client = client_of("Things", vec![]);
        let mut whole = export_of("a", &[], message("Missing"), Return::Unit);
        whole.input = Input::Message(param_of("request"));
        let said = format!(
            "{:#}",
            call_arm(&definitions(), "svc", &client, &whole).expect_err("no")
        );
        assert!(said.contains("missing from the descriptor set"), "{said}");
    }

    #[test]
    fn a_function_that_awaits_or_a_name_the_wrapper_cannot_spell_is_refused() {
        let client = client_of("Things", vec![]);
        let awaiting = Export {
            shape: Shape::Function,
            ..export_of("b", &[], message("Other"), Return::Unit)
        };
        let said = format!(
            "{:#}",
            call_arm(&definitions(), "svc", &client, &awaiting).expect_err("no")
        );
        assert!(said.contains("is not synchronous"), "{said}");
        let unspellable = export_of("a__b", &[], message("Other"), Return::Unit);
        assert!(call_arm(&definitions(), "svc", &client, &unspellable).is_err());
    }

    fn object_client(ty: &str) -> Client {
        as_object(client_of(ty, vec![]))
    }

    fn object_arm(client: &Client, export: &Export) -> String {
        call_arm(&definitions(), "svc", client, export).expect("an arm")
    }

    #[test]
    fn an_export_that_makes_an_object_keeps_it_and_an_async_one_is_awaited() {
        let returns = Return::Object {
            name: "WidgetView".to_owned(),
            error: None,
        };
        let open = export_of(
            "open_view",
            &["id"],
            message("OpenViewArgs"),
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        assert_eq!(
            object_arm(&client_of("WidgetsClient", vec![]), &open),
            "      case \"svc__WidgetsClient__open_view\": {\n        const a = fromBinary(W.OpenViewArgsSchema, c.args);\n        return this.object(c, await this.cl<Pkg.WidgetsClient>(c).openView(a.id, { signal }));\n      }\n"
        );
        let label = Export {
            sync: true,
            ..export_of("label", &[], Wire::Empty, returns)
        };
        assert_eq!(
            object_arm(&object_client("WidgetView"), &label),
            "      case \"svc__WidgetView__label\": {\n        return this.object(c, this.cl<Pkg.WidgetView>(c).label());\n      }\n"
        );
    }

    #[test]
    fn a_method_of_an_object_runs_on_the_object_the_call_names() {
        let reload = export_of(
            "reload",
            &[],
            Wire::Empty,
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        assert_eq!(
            object_arm(&object_client("WidgetView"), &reload),
            "      case \"svc__WidgetView__reload\": {\n        return this.object(c, await this.cl<Pkg.WidgetView>(c).reload({ signal }));\n      }\n"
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
            "      case \"svc__WidgetView__name\": {\n        return ok(toBinary(wkt.StringValueSchema, create(wkt.StringValueSchema, { value: this.cl<Pkg.WidgetView>(c).name() })));\n      }\n"
        );
    }

    #[test]
    fn objects_an_export_takes_are_the_objects_of_the_command_in_parameter_order() {
        let same = same_widget();
        assert_eq!(
            object_arm(&client_of("WidgetsClient", vec![]), &same),
            "      case \"svc__WidgetsClient__same_widget\": {\n        return ok(toBinary(wkt.BoolValueSchema, create(wkt.BoolValueSchema, { value: this.cl<Pkg.WidgetsClient>(c).sameWidget(this.ob<Pkg.WidgetView>(c, 0), this.ob<Pkg.WidgetView>(c, 1)) })));\n      }\n"
        );
        let mut mixed = Export {
            args: message("IsOpenArgs"),
            ..same
        };
        mixed.input = Input::Fields(vec![object_param("a"), param_of("kind")]);
        let text = object_arm(&client_of("WidgetsClient", vec![]), &mixed);
        assert!(
            text.contains("const a = fromBinary(W.IsOpenArgsSchema, c.args);")
                && text.contains(".sameWidget(this.ob<Pkg.WidgetView>(c, 0), a.kind)"),
            "{text}"
        );
    }

    #[test]
    fn an_object_facet_the_members_file_does_not_lock_renders_unsupported() {
        let open = export_of(
            "open_view",
            &[],
            Wire::Empty,
            Return::Object {
                name: "WidgetView".to_owned(),
                error: Some(ErrorRef::Sdk),
            },
        );
        let client = client_of("WidgetsClient", vec![]);
        let none = ObjectRows::default();
        assert_eq!(
            gated_arm(
                &definitions(),
                "svc",
                &none,
                &client,
                &open,
                unsupported_arm,
                call_arm
            )
            .expect("an arm"),
            "      case \"svc__WidgetsClient__open_view\": {\n        return unsupported(\"object.open_view\");\n      }\n"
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
                &none,
                &client,
                &plain,
                unsupported_arm,
                call_arm
            )
            .expect("an arm")
            .contains("this.cl<Pkg.WidgetsClient>(c).ping();")
        );
    }

    #[test]
    fn a_release_calls_the_member_the_row_locks_and_without_the_row_is_unsupported() {
        let model = Model::from_source(
            "#[client(object)]\npub struct WidgetView;\n#[client(object)]\npub struct Label;",
        )
        .expect("a model");
        let members = crate::native_tests::members::Members::parse(
            "schema = \"bones.sdk.members.v1\"\nsurface = \"sdk-object\"\ntargets = [\"typescript\"]\n\
             [typescript.\"object.release\"]\nmember = \"view.free(): void\"\nsig = \"x\"\nsrc = \"C1\"\n\
             [typescript.\"object.collect\"]\nmember = \"FinalizationRegistry\"\nsig = \"x\"\nsrc = \"C1\"\n",
        )
        .expect("members");
        let rows = ObjectRows::of(&members, "typescript");
        let method = release_method(&model, &rows);
        assert!(
            method.contains(
                "if (object instanceof W.WidgetView) {\n      object.free();\n      return unit();\n    }"
            ) && method.contains("if (object instanceof W.Label) {"),
            "{method}"
        );
        assert!(
            method.contains("release(id: bigint): Outcome {"),
            "{method}"
        );
        let refused =
            "  release(_id: bigint): Outcome {\n    return unsupported(\"object.release\");\n  }\n";
        assert_eq!(release_method(&model, &ObjectRows::default()), refused);
        assert_eq!(release_method(&Model::default(), &rows), refused);
        assert_eq!(
            gc_statement(&rows),
            "    if (g.objects) this.forgetObjects();\n"
        );
        assert_eq!(
            gc_statement(&ObjectRows::default()),
            "    if (g.objects) return unsupported(\"object.collect\");\n"
        );
    }

    #[test]
    fn the_guard_package_and_the_guard_surface_come_together() {
        #[derive(clap::Parser)]
        struct Parsed {
            #[command(flatten)]
            args: LaneTypescriptArgs,
        }
        let parse = |extra: &[&str]| {
            let base = [
                "lane",
                "--crate",
                "c",
                "--methods",
                "m",
                "--lane-crate",
                "l",
                "--out",
                "o",
                "--descriptor",
                "d",
            ];
            <Parsed as clap::Parser>::try_parse_from(base.iter().chain(extra))
                .map(|parsed| parsed.args.guard_package)
                .map_err(|error| error.kind())
        };
        let missing = Err(clap::error::ErrorKind::MissingRequiredArgument);
        assert_eq!(parse(&["--guard-package", "p"]), missing);
        assert_eq!(parse(&["--guard-surface", "s"]), missing);
        assert_eq!(
            parse(&["--guard-package", "p", "--guard-surface", "s"]),
            Ok(Some("p".to_owned()))
        );
        assert_eq!(parse(&[]), Ok(None));
    }

    #[test]
    fn a_client_is_opened_through_the_entry_with_its_options_and_the_sdk_keeps_every_client() {
        let mut client = client_of("ThingsClient", vec![]);
        assert_eq!(
            open_arm("Svc", &client),
            "      case \"ThingsClient\":\n        return this.keep(o, (await this.build(o, (s, b) => W.svcSdk(s, { ...b }))).thingsClient);\n"
        );
        client.options = Some(ProtoRef {
            path: "t::Opts".to_owned(),
            full_name: "t.v1.Opts".to_owned(),
        });
        assert!(
            open_arm("Svc", &client).contains("{ ...b, ...fromBinary(W.OptsSchema, o.options) }")
        );
        let other = client_of("MoreClient", vec![]);
        let sdk = sdk_arm("Svc", &[&client, &other]);
        assert!(sdk.contains("case \"SvcSdk\": {"), "{sdk}");
        assert!(
            sdk.contains("keepAll(o, { ThingsClient: s.thingsClient, MoreClient: s.moreClient })")
        );
        assert_eq!(sdk_arm("Svc", &[]), "");
    }
}

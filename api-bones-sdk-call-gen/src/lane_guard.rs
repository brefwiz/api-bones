// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The request guards of `lane typescript`: the requirement message found in
//! the descriptor set and the fragments of the program that run a request
//! through a factory of the guard package.
//!
//! A requirement is the one message with a oneof whose cases all carry the
//! field option `bones.v1.guard_factory`. A case names the factory it selects:
//! a `string` case is passed to it after the verifier, a `bool` case that is
//! true passes the verifier alone and one that is false is `unsupported`.
//! Without a guard package every fragment is empty, so the program of a crate
//! without guards carries nothing of this module.

use std::fmt::Write as _;

use anyhow::{bail, ensure};
use api_bones_sdk_gen::wrapper_common::Contract;
use prost_reflect::{FieldDescriptor, Kind};

/// The field option that names the factory of a requirement case.
const OPTION: &str = "bones.v1.guard_factory";

/// The guard package the program imports and the surface that names its
/// factories.
pub(crate) struct GuardPackage<'a> {
    pub(crate) package: &'a str,
    pub(crate) surface: &'a str,
}

/// What a requirement case passes to its factory besides the verifier.
#[derive(Debug, PartialEq, Eq)]
enum Argument {
    /// The string of the case.
    Text,
    /// Nothing: the case is a flag.
    Flag,
}

/// One case of the requirement oneof.
#[derive(Debug)]
struct Case {
    /// The name of the case as protobuf-es spells it.
    name: String,
    factory: String,
    argument: Argument,
}

/// The requirement message and the cases of its annotated oneof.
#[derive(Debug)]
struct Requirement {
    message: String,
    /// The name of the oneof as protobuf-es spells it.
    oneof: String,
    cases: Vec<Case>,
}

/// The text each guard placeholder of the template is filled with.
#[derive(Debug, Default)]
pub(crate) struct Fragments {
    pub(crate) imports: String,
    pub(crate) host: String,
    pub(crate) method: String,
    pub(crate) case: String,
    pub(crate) hello: String,
}

/// The fragments of the program for `guards`, all empty without a guard
/// package. `schema` spells the schema of a message in the program.
///
/// # Errors
///
/// A guard package and no annotated oneof, more than one, a oneof only part of
/// whose cases are annotated, an annotated field outside a oneof, an annotated
/// descriptor set without a guard package, and a case that is neither a
/// `string` nor a `bool`.
pub(crate) fn fragments(
    contract: &Contract,
    guards: Option<&GuardPackage<'_>>,
    schema: impl Fn(&str) -> String,
) -> anyhow::Result<Fragments> {
    let mut found = discover(contract)?;
    let Some(guards) = guards else {
        if let Some(requirement) = found.first() {
            bail!(
                "`{}` carries `{OPTION}`; name its guard package with --guard-package and --guard-surface",
                requirement.message
            );
        }
        return Ok(Fragments::default());
    };
    ensure!(
        found.len() <= 1,
        "more than one oneof carries `{OPTION}`: {}",
        found
            .iter()
            .map(|r| format!("`{}.{}`", r.message, r.oneof))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let Some(requirement) = found.pop() else {
        bail!(
            "--guard-package {} is given, but no oneof of the descriptor set carries `{OPTION}`",
            guards.package
        );
    };
    Ok(Fragments {
        imports: imports(guards.package),
        host: host(guards, &requirement),
        method: method(&schema(&requirement.message), &requirement),
        case: "        case \"guard\":\n          return await this.guard(command.op.value);\n"
            .to_owned(),
        hello: "    guards: GUARDS.map(([factory, surface]) => create(GuardDeclSchema, { factory, surface })),\n"
            .to_owned(),
    })
}

/// Every oneof of the descriptor set whose cases carry the option.
fn discover(contract: &Contract) -> anyhow::Result<Vec<Requirement>> {
    let Some(option) = contract.pool().get_extension_by_name(OPTION) else {
        return Ok(Vec::new());
    };
    let factory = |field: &FieldDescriptor| {
        let options = field.options();
        if !options.has_extension(&option) {
            return None;
        }
        options.get_extension(&option).as_str().map(str::to_owned)
    };
    let mut found = Vec::new();
    for message in contract.pool().all_messages() {
        for field in message.fields() {
            ensure!(
                factory(&field).is_none()
                    || field
                        .containing_oneof()
                        .is_some_and(|oneof| !oneof.is_synthetic()),
                "`{}` carries `{OPTION}` but is no case of a oneof",
                field.full_name()
            );
        }
        for oneof in message.oneofs().filter(|oneof| !oneof.is_synthetic()) {
            let fields: Vec<FieldDescriptor> = oneof.fields().collect();
            if fields.iter().all(|field| factory(field).is_none()) {
                continue;
            }
            let mut cases = Vec::new();
            for field in &fields {
                let Some(factory) = factory(field) else {
                    bail!(
                        "`{}` carries no `{OPTION}` while other cases of `{}` do",
                        field.full_name(),
                        oneof.full_name()
                    );
                };
                let argument = match field.kind() {
                    Kind::String => Argument::Text,
                    Kind::Bool => Argument::Flag,
                    other => bail!(
                        "`{}` is a {other:?} case; a guard case is a string or a bool",
                        field.full_name()
                    ),
                };
                cases.push(Case {
                    name: camel(field.name()),
                    factory,
                    argument,
                });
            }
            found.push(Requirement {
                message: message.full_name().to_owned(),
                oneof: camel(oneof.name()),
                cases,
            });
        }
    }
    Ok(found)
}

/// The protobuf-es spelling of a proto field or oneof name.
fn camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn imports(package: &str) -> String {
    format!(
        "import {{ createServer }} from \"node:http\";\nimport type {{ AddressInfo }} from \"node:net\";\nimport express from \"express\";\nimport type {{ NextFunction, Request as ExpressRequest, Response as ExpressResponse, Router }} from \"express\";\nimport * as G from \"{package}\";\nimport {{ GuardDeclSchema, GuardedSchema }} from \"./pb/bones/sdk/testkit/v1/lane_pb.js\";\nimport type {{ Guard }} from \"./pb/bones/sdk/testkit/v1/lane_pb.js\";\n"
    )
}

/// The module-level text of the program: the factories it declares, the check
/// that the guard package exports each, and the server the guards run on.
fn host(guards: &GuardPackage<'_>, requirement: &Requirement) -> String {
    let mut declared = String::new();
    for case in &requirement.cases {
        let _ = writeln!(
            declared,
            "  [\"{}\", \"{}\"],",
            case.factory, guards.surface
        );
    }
    HOST.replace("@DECLARED@", &declared)
        .replace("@PACKAGE@", guards.package)
}

/// The method of `Lane` that builds the guard a requirement selects.
fn method(schema: &str, requirement: &Requirement) -> String {
    let mut arms = String::new();
    for case in &requirement.cases {
        let Case {
            name,
            factory,
            argument,
        } = case;
        let (refusal, passed) = match argument {
            Argument::Text => (String::new(), ", requirement.value"),
            Argument::Flag => (
                format!(
                    "        if (!requirement.value) return unsupported(\"guard.{name}=false\");\n"
                ),
                "",
            ),
        };
        let _ = write!(
            arms,
            "      case \"{name}\": {{\n{refusal}        const verifier = this.#verifier<Parameters<typeof G.{factory}>[0]>(g.verifier);\n        return this.#guarded(g, \"{factory}\", verifier.host, G.{factory}(verifier.object{passed}));\n      }}\n"
        );
    }
    METHOD
        .replace("@SCHEMA@", schema)
        .replace("@ONEOF@", &requirement.oneof)
        .replace("@ARMS@", &arms)
}

const HOST: &str = r#"/** Every guard factory the dispatch below calls, with the surface that names it. */
const GUARDS: readonly (readonly [string, string])[] = [
@DECLARED@];

for (const [factory] of GUARDS) {
  if (typeof (G as unknown as Record<string, unknown>)[factory] !== "function") throw new Error(`@PACKAGE@ exports no guard factory ${factory}`);
}

type GuardHandler = (request: ExpressRequest, response: ExpressResponse, next: NextFunction) => void | Promise<void>;

/** The request header that routes a request to the router of its command. */
const GUARD_HEADER = "x-lane-guard";

const GUARD_METHODS = ["delete", "get", "head", "options", "patch", "post", "put"];

/** The one Express app of the process; each guard command runs on a router of its own. */
class GuardApp {
  readonly #routers = new Map<string, Router>();
  #port: Promise<number> | undefined;
  #requests = 0;

  #listen(): Promise<number> {
    const app = express();
    app.use((request, response, next) => {
      const router = this.#routers.get(String(request.headers[GUARD_HEADER]));
      if (router === undefined) next();
      else router(request, response, next);
    });
    const server = createServer(app);
    return new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.unref();
        resolve((server.address() as AddressInfo).port);
      });
    });
  }

  /** Mounts `guard` on the path of `g`, sends the request of `g` through it and answers what came back. */
  async run(g: Guard, guard: GuardHandler): Promise<{ status: number; body: string; passed: boolean }> {
    const method = g.method.toLowerCase();
    if (!GUARD_METHODS.includes(method)) throw new Unsupported(`guard.method ${g.method}`);
    const key = String(++this.#requests);
    let passed = false;
    const router = express.Router();
    router[method as "get"](new URL(g.path, "http://guard").pathname, guard, (_request, response) => {
      passed = true;
      response.status(200).send("passed");
    });
    this.#routers.set(key, router);
    try {
      const port = await (this.#port ??= this.#listen());
      const headers: Record<string, string> = { [GUARD_HEADER]: key };
      if (g.authorization !== undefined) headers["authorization"] = g.authorization;
      const answer = await fetch(`http://127.0.0.1:${port}${g.path}`, { method: method.toUpperCase(), headers });
      const body = await answer.text();
      return { status: answer.status, body, passed };
    } finally {
      this.#routers.delete(key);
    }
  }
}

const guardApp = new GuardApp();

"#;

const METHOD: &str = r#"  /** Runs the request of `g` through the guard its requirement selects. */
  async guard(g: Guard): Promise<Outcome> {
    const requirement = fromBinary(@SCHEMA@, g.requirement).@ONEOF@;
    switch (requirement.case) {
@ARMS@      default:
        return unsupported(`guard.${String(requirement.case)}`);
    }
  }

  /** The object a guard verifies with, and the host it was kept under. */
  #verifier<T>(id: bigint): { object: T; host: bigint } {
    const found = this.#objects.has(id) ? this.#clients.get(id) : undefined;
    if (found === undefined) throw new Unsupported(`verifier object ${id}`);
    return { object: found.client as T, host: found.host };
  }

  async #guarded(g: Guard, factory: string, host: bigint, guard: GuardHandler): Promise<Outcome> {
    const answered = await guardApp.run(g, (request, response, next) => hostScope.run(host, () => guard(request, response, next)));
    return { case: "guarded", value: create(GuardedSchema, { ...answered, factory }) };
  }

"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// A contract of `t.v1` messages that may annotate their fields with the
    /// option, declared beside them under its published name.
    fn annotated(messages: &str) -> Contract {
        let dir = crate::wrapper_common::testkit::scratch("guard");
        std::fs::create_dir_all(dir.join("bones/v1")).expect("a directory");
        std::fs::write(
            dir.join("bones/v1/guard.proto"),
            "syntax = \"proto3\";\npackage bones.v1;\nimport \"google/protobuf/descriptor.proto\";\n\
             extend google.protobuf.FieldOptions { string guard_factory = 5102383; }\n",
        )
        .expect("a proto");
        let source = format!(
            "syntax = \"proto3\";\npackage t.v1;\nimport \"bones/v1/guard.proto\";\n{messages}"
        );
        let set = api_bones_descriptor_support::compile_source(&dir, "t/v1/t.proto", &source);
        std::fs::remove_dir_all(&dir).expect("cleaned");
        Contract::decode(&set).expect("a set")
    }

    const REQUIREMENT: &str = "message Requirement { oneof kind_of {\
         bool authenticated = 1 [(bones.v1.guard_factory) = \"requireAuth\"];\
         string org_scope = 2 [(bones.v1.guard_factory) = \"requireOrgScope\"]; } }";

    const GUARDS: GuardPackage<'static> = GuardPackage {
        package: "@t/guards",
        surface: "middleware",
    };

    fn emitted(contract: &Contract) -> anyhow::Result<Fragments> {
        fragments(contract, Some(&GUARDS), |name| format!("<{name}>"))
    }

    fn refusal(messages: &str) -> String {
        emitted(&annotated(messages))
            .expect_err("a refusal")
            .to_string()
    }

    #[test]
    fn a_string_case_passes_its_value_and_a_flag_case_passes_the_verifier_alone() {
        let fragments = emitted(&annotated(REQUIREMENT)).expect("fragments");
        assert!(
            fragments
                .method
                .contains("fromBinary(<t.v1.Requirement>, g.requirement).kindOf;"),
            "{}",
            fragments.method
        );
        assert!(fragments.method.contains(
            "      case \"orgScope\": {\n        const verifier = this.#verifier<Parameters<typeof G.requireOrgScope>[0]>(g.verifier);\n        return this.#guarded(g, \"requireOrgScope\", verifier.host, G.requireOrgScope(verifier.object, requirement.value));\n      }\n"
        ));
        assert!(fragments.method.contains(
            "      case \"authenticated\": {\n        if (!requirement.value) return unsupported(\"guard.authenticated=false\");\n"
        ));
        assert!(
            fragments
                .method
                .contains("G.requireAuth(verifier.object));")
        );
        assert!(
            fragments
                .imports
                .contains("import * as G from \"@t/guards\";")
        );
        assert!(fragments.host.contains(
            "  [\"requireAuth\", \"middleware\"],\n  [\"requireOrgScope\", \"middleware\"],\n];"
        ));
        assert!(fragments.case.contains("case \"guard\":"));
        assert!(fragments.hello.contains("guards: GUARDS.map("));
    }

    #[test]
    fn a_contract_without_guards_and_without_a_package_adds_nothing() {
        let contract = annotated("message Plain { string id = 1; }");
        let fragments = fragments(&contract, None, str::to_owned).expect("fragments");
        assert_eq!(
            [
                fragments.imports,
                fragments.host,
                fragments.method,
                fragments.case,
                fragments.hello
            ]
            .concat(),
            ""
        );
    }

    #[test]
    fn a_guard_package_without_an_annotated_oneof_is_refused() {
        let why = refusal("message Plain { string id = 1; }");
        assert!(why.contains("no oneof of the descriptor set"), "{why}");
    }

    #[test]
    fn a_second_annotated_oneof_is_refused() {
        let why = refusal(&format!(
            "{REQUIREMENT}\nmessage Other {{ oneof o {{ string a = 1 [(bones.v1.guard_factory) = \"f\"]; }} }}"
        ));
        assert!(why.contains("more than one oneof"), "{why}");
    }

    #[test]
    fn a_partly_annotated_oneof_and_a_field_outside_a_oneof_are_refused() {
        let partly = refusal(
            "message R { oneof k { string a = 1 [(bones.v1.guard_factory) = \"f\"]; string b = 2; } }",
        );
        assert!(partly.contains("`t.v1.R.b` carries no"), "{partly}");
        let outside = refusal("message R { string a = 1 [(bones.v1.guard_factory) = \"f\"]; }");
        assert!(outside.contains("is no case of a oneof"), "{outside}");
    }

    #[test]
    fn a_case_that_is_neither_a_string_nor_a_bool_is_refused() {
        let why =
            refusal("message R { oneof k { uint32 a = 1 [(bones.v1.guard_factory) = \"f\"]; } }");
        assert!(why.contains("a string or a bool"), "{why}");
    }

    #[test]
    fn an_annotated_contract_without_a_guard_package_is_refused() {
        let why = fragments(&annotated(REQUIREMENT), None, str::to_owned)
            .expect_err("a refusal")
            .to_string();
        assert!(why.contains("--guard-package"), "{why}");
    }
}

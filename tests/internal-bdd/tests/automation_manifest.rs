// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `features/automation_manifest.feature`.
//!
//! The compiler and the signature check are library code callers embed
//! directly; no generated contract reaches them (SPEC.md
//! `internal_behavior_owners`).

use api_bones_automation::signature::{
    AdmitError, SigningKey, TrustedKey, VerifyError, admit, sign, signed_manifest,
};
use api_bones_automation::{
    CheckedSurface, CompileError, CompileInput, DocumentError, DocumentPhase, ManifestError,
    SurfaceInput, check_surface, compile, declaration_digest, read_header,
};
use cucumber::{World, given, then, when};
use prost_reflect::DynamicMessage;
use protox::Compiler;

#[path = "../../../api-bones-automation/tests/support/document.rs"]
mod document;
#[path = "../../shared/orders_contract.rs"]
mod orders_contract;
#[path = "../../../api-bones-automation/tests/support/resolver.rs"]
mod resolver;
#[path = "../../../api-bones-automation/tests/support/subject_checks.rs"]
mod subject_checks;
use orders_contract::ORDERS_CONTRACT as GOOD;
use resolver::{PATH, Resolver};
use subject_checks::CHECKED;
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[derive(Default, World)]
struct ManifestWorld {
    source: String,
    outcome: Option<Result<Vec<u8>, CompileError>>,
    surface: Option<Result<CheckedSurface, CompileError>>,
    manifest: Vec<u8>,
    envelope: Vec<u8>,
    trusted: Vec<TrustedKey>,
    admitted: Option<Result<(), AdmitError>>,
    document: Option<document::Fixture>,
    checked: Option<Result<(), DocumentError>>,
}

impl std::fmt::Debug for ManifestWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManifestWorld").finish()
    }
}

fn mutate(from: &str, to: &str) -> String {
    assert!(GOOD.contains(from), "fixture lacks {from:?}");
    GOOD.replacen(from, to, 1)
}

/// The contract with `Ship` turned into a read that resolves orders, binds
/// their `value` and looks saved ones up through `lookup`.
fn looking_up(value: &str, lookup: &str) -> String {
    mutate(
        "effect: ACTION_EFFECT_COMPENSABLE",
        &format!(
            "effect: ACTION_EFFECT_PURE resolves: {{ query_field: \"order_id\", results_field: \"orders\", value_field: \"{value}\", label_field: \"id\", lookup_method: \"{lookup}\" }}"
        ),
    )
    .replacen(
        "message ShipResponse { string shipment_id = 1; }",
        "message Found {\n\
           string id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];\n\
           int64 quantity = 2 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];\n\
         }\n\
         message ShipResponse { repeated Found orders = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL]; }\n\
         message GetOrderRequest { string id = 1; }\n\
         message BatchGetOrdersRequest { repeated string ids = 1; }\n\
         message OrderResult { string id = 1; oneof outcome { Found item = 2; bones.v1.ItemError error = 3; } }\n\
         message BatchGetOrdersResponse { repeated OrderResult results = 1; }",
        1,
    )
    .replacen(
        "import \"bones/v1/annotations.proto\";",
        "import \"bones/v1/annotations.proto\";\nimport \"bones/v1/batch.proto\";",
        1,
    )
    .replacen(
        "  rpc Ship(",
        "  rpc GetOrder(GetOrderRequest) returns (Found) {\n\
         option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: \"orders:ship\" };\n\
         option idempotency_level = NO_SIDE_EFFECTS; }\n\
         rpc BatchGetOrders(BatchGetOrdersRequest) returns (BatchGetOrdersResponse) {\n\
         option (bones.v1.batch_of) = \"GetOrder\"; option idempotency_level = NO_SIDE_EFFECTS;\n\
         option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: \"orders:ship\" }; }\n  rpc Ship(",
        1,
    )
}

/// The contract whose template also takes order tasks, with `start` set on its
/// match when it is not empty.
fn taking_tasks(start: &str) -> String {
    mutate(
        "trigger: { event: \"orders.v1.OrderPlaced\" }",
        &format!(
            "trigger: {{ event: \"orders.v1.OrderPlaced\" }} handles: {{ subjects: {{ kind: \"order\" }} {start} }}"
        ),
    )
}

fn reading_the_subject(source: &str) -> String {
    source.replacen(
        "trigger_field: \"order_id\"",
        "task_subject: { kind: \"order\" }",
        1,
    )
}

fn defective(defect: &str) -> String {
    match defect {
        "a template with neither trigger nor handles" => {
            mutate("      trigger: { event: \"orders.v1.OrderPlaced\" }\n", "")
        }
        "a template taking tasks without saying how they start" => {
            reading_the_subject(&taking_tasks(""))
        }
        "a template taking tasks that reads its trigger" => {
            taking_tasks("start: TASK_START_OFFERED")
        }
        "a trigger without a label" => mutate("{ label: { text: \"Order placed\" } }", "{}"),
        "an action without an effect" => mutate("      effect: ACTION_EFFECT_COMPENSABLE\n", ""),
        "an action without a required grant" => mutate(", requires: \"orders:ship\"", ""),
        "an action that streams its response" => {
            mutate("returns (ShipResponse)", "returns (stream ShipResponse)")
        }
        "a template naming an undeclared trigger" => {
            mutate("orders.v1.OrderPlaced\" }", "orders.v1.Nope\" }")
        }
        "a template step on a person-reserved action" => mutate(
            "effect: ACTION_EFFECT_COMPENSABLE",
            "effect: ACTION_EFFECT_COMPENSABLE person_reserved: true",
        ),
        "an action that is person-reserved and planner-pinned" => mutate(
            "effect: ACTION_EFFECT_COMPENSABLE",
            "effect: ACTION_EFFECT_COMPENSABLE person_reserved: true planner_pinned: true",
        ),
        "a lasting action that does not declare its idempotency" => {
            mutate("      idempotency: IDEMPOTENCY_MODE_NATURAL\n", "")
        }
        "a resolver on an action that is not a read" => mutate(
            "effect: ACTION_EFFECT_COMPENSABLE",
            "effect: ACTION_EFFECT_COMPENSABLE resolves: { query_field: \"order_id\", results_field: \"shipment_id\", value_field: \"x\", label_field: \"y\" }",
        ),
        "a resolver whose lookup is not a batch get" => looking_up("id", "Ship"),
        "a resolver that looks up a value that is not text" => {
            looking_up("quantity", "BatchGetOrders")
        }
        "a request that carries an untyped payload" => mutate(
            "message ShipRequest { string order_id = 1; }",
            "message ShipRequest { string order_id = 1; google.protobuf.Any extra = 2; }",
        )
        .replacen(
            "import \"bones/v1/annotations.proto\";",
            "import \"bones/v1/annotations.proto\";\nimport \"google/protobuf/any.proto\";",
            1,
        ),
        "a request that is itself an untyped payload" => {
            mutate("rpc Ship(ShipRequest)", "rpc Ship(google.protobuf.Any)").replacen(
                "import \"bones/v1/annotations.proto\";",
                "import \"bones/v1/annotations.proto\";\nimport \"google/protobuf/any.proto\";",
                1,
            )
        }
        "a trigger field without a classification" => mutate(
            " [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL]",
            "",
        ),
        "a template naming its own product" => {
            mutate("trigger: { event:", "trigger: { product: \"orders\" event:")
        }
        "a template with no steps" => {
            let start = GOOD.find("      steps: {").expect("steps");
            let end = GOOD.find("    }\n  };\n  rpc Ship").expect("document end");
            format!("{}{}", &GOOD[..start], &GOOD[end..])
        }
        other => panic!("unknown defect {other}"),
    }
}

fn defective_mark(defect: &str) -> String {
    let (from, to) = match defect {
        "names no subject" => (r#"subject: { kind: "order", field: "order_id" }"#, ""),
        "may have side effects" => ("option idempotency_level = NO_SIDE_EFFECTS;", ""),
        "declares no missing-record error" => (r#"option (bones.v1.errors) = "NOT_FOUND";"#, ""),
        "requires no scope" => (r#", requires: "orders:read""#, ""),
        "binds members of a oneof" => (
            "string order_id = 1;\n  string list_id = 2;",
            "oneof target { string order_id = 1; string list_id = 2; }",
        ),
        "pages its answer" => (
            "optional string view = 3;",
            "optional bones.v1.OffsetPageRequest page = 3;",
        ),
        "demands a consumer permission" => (
            r#"requires: "orders:read""#,
            r#"requires: "orders:read", consumer_permission: "read""#,
        ),
        other => panic!("unknown defect {other}"),
    };
    assert!(CHECKED.contains(from), "fixture lacks {from:?}");
    CHECKED.replacen(from, to, 1)
}

#[given("an orders contract that marks a read as the check of a subject kind")]
fn given_marked(world: &mut ManifestWorld) {
    world.source = CHECKED.to_owned();
}

#[given(expr = "an orders contract whose marked read {}")]
fn given_defective_mark(world: &mut ManifestWorld, defect: String) {
    world.source = defective_mark(&defect);
}

#[then(expr = "the manifest needs format {int} and lists the check {string} requiring {string}")]
fn then_lists_check(world: &mut ManifestWorld, format: u32, method: String, grant: String) {
    let bytes = world.outcome.as_ref().unwrap().as_ref().expect("compiled");
    assert_eq!(read_header(bytes).unwrap().format, format);
    let mut compiler = Compiler::with_file_resolver(Resolver(world.source.clone()));
    compiler.include_imports(true);
    compiler
        .open_file("bones/v1/automation_manifest.proto")
        .expect("the shipped manifest compiles");
    let manifest = DynamicMessage::decode(
        compiler
            .descriptor_pool()
            .get_message_by_name("bones.v1.AutomationManifest")
            .expect("manifest message"),
        bytes.as_slice(),
    )
    .expect("the manifest decodes");
    let checks = manifest.get_field_by_name("subject_checks").expect("field");
    let check = checks.as_list().expect("a list")[0]
        .as_message()
        .expect("a check")
        .clone();
    let listed = check.get_field_by_name("method").expect("method");
    assert_eq!(listed.as_str(), Some(method.as_str()));
    let grants = check.get_field_by_name("grants").expect("grants");
    let grants: Vec<_> = grants
        .as_list()
        .expect("a list")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(grants, [grant.as_str()]);
}

#[given(
    expr = "a signed format-2 manifest of product {string} with a subject check, under key {string} valid from {int} to {int}"
)]
fn given_downgraded_check(
    world: &mut ManifestWorld,
    product: String,
    keyid: String,
    from: i64,
    to: i64,
) {
    world.source = CHECKED.to_owned();
    compile_world(world, &product, "1.2.3");
    let manifest = world.outcome.take().unwrap().expect("compiled");
    // `format` is field 1, so it leads the bytes as a two-byte varint field.
    assert_eq!(manifest[..2], [0x08, 3]);
    world.manifest = [&[0x08, 2], &manifest[2..]].concat();
    sign_world(world, &keyid, from, to);
}

fn compile_world(world: &mut ManifestWorld, product: &str, version: &str) {
    let set = descriptor_set(&world.source);
    let sources = [(PATH.to_owned(), world.source.as_bytes().to_vec())];
    world.outcome = Some(compile(&CompileInput {
        descriptor_set: &set,
        sources: &sources,
        product,
        version,
        commit: COMMIT,
    }));
}

fn descriptor_set(source: &str) -> Vec<u8> {
    let mut compiler = Compiler::with_file_resolver(Resolver(source.to_owned()));
    compiler.include_imports(true);
    compiler.open_file(PATH).expect("fixture compiles");
    compiler.encode_file_descriptor_set()
}

#[given("an orders contract whose resolver looks saved orders up through their batch get")]
fn given_lookup(world: &mut ManifestWorld) {
    world.source = looking_up("id", "BatchGetOrders");
}

#[given("an orders contract whose template takes order tasks")]
fn given_task_template(world: &mut ManifestWorld) {
    world.source = reading_the_subject(&taking_tasks("start: TASK_START_AUTOMATIC"));
}

#[when("the declarations are checked without a product identity")]
fn when_checked(world: &mut ManifestWorld) {
    let set = descriptor_set(&world.source);
    let sources = [(PATH.to_owned(), world.source.as_bytes().to_vec())];
    world.surface = Some(check_surface(&SurfaceInput {
        descriptor_set: &set,
        sources: &sources,
    }));
}

#[then("the check lists the declared trigger, action and template")]
fn then_lists(world: &mut ManifestWorld) {
    let checked = world.surface.as_ref().unwrap().as_ref().expect("checked");
    assert_eq!(checked.triggers, ["orders.v1.OrderPlaced"]);
    assert_eq!(checked.actions, ["orders.v1.Orders.Ship"]);
    assert_eq!(checked.templates, ["ship-on-order"]);
}

#[then(expr = "the check gives the digest the release manifest of product {string} carries")]
fn then_same_digest(world: &mut ManifestWorld, product: String) {
    compile_world(world, &product, "1.2.3");
    let bytes = world.outcome.as_ref().unwrap().as_ref().expect("compiled");
    let checked = world.surface.as_ref().unwrap().as_ref().expect("checked");
    assert_eq!(
        checked.declaration_digest,
        read_header(bytes).unwrap().declaration_digest
    );
}

#[then(expr = "the check is refused under rule {string}")]
fn then_check_refused(world: &mut ManifestWorld, name: String) {
    match world.surface.as_ref().unwrap() {
        Err(CompileError::Refused(list)) => {
            assert!(list.iter().any(|r| r.rule.as_str() == name), "{list:?}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[given("a valid orders contract")]
fn given_valid(world: &mut ManifestWorld) {
    world.source = GOOD.to_owned();
}

#[given(expr = "an orders contract with {}")]
fn given_defective(world: &mut ManifestWorld, defect: String) {
    world.source = defective(&defect);
}

#[when(expr = "the release {string} of product {string} is compiled")]
fn when_compiled(world: &mut ManifestWorld, version: String, product: String) {
    compile_world(world, &product, &version);
}

#[then(
    expr = "the manifest names product {string}, version {string} and the digest of the contract source"
)]
fn then_names(world: &mut ManifestWorld, product: String, version: String) {
    let bytes = world.outcome.as_ref().unwrap().as_ref().expect("compiled");
    let header = read_header(bytes).unwrap();
    assert_eq!(header.product, product);
    assert_eq!(header.version, version);
    assert_eq!(
        header.declaration_digest,
        declaration_digest(&[(PATH.to_owned(), world.source.as_bytes().to_vec())])
    );
}

#[then("compiling again gives the same bytes")]
fn then_deterministic(world: &mut ManifestWorld) {
    let first = world.outcome.take().unwrap().expect("compiled");
    compile_world(world, "orders", "1.2.3");
    assert_eq!(world.outcome.as_ref().unwrap().as_ref().unwrap(), &first);
}

#[then(expr = "the compilation is refused under rule {string}")]
fn then_refused(world: &mut ManifestWorld, name: String) {
    match world.outcome.as_ref().unwrap() {
        Err(CompileError::Refused(list)) => {
            assert!(list.iter().any(|r| r.rule.as_str() == name), "{list:?}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn key(keyid: &str) -> SigningKey {
    let seed = if keyid == "k1" { 7 } else { 8 };
    SigningKey::from_bytes(&[seed; 32])
}

#[given(
    expr = "a signed manifest of product {string} under key {string} valid from {int} to {int}"
)]
fn given_signed(world: &mut ManifestWorld, product: String, keyid: String, from: i64, to: i64) {
    world.source = GOOD.to_owned();
    compile_world(world, &product, "1.2.3");
    world.manifest = world.outcome.take().unwrap().expect("compiled");
    sign_world(world, &keyid, from, to);
}

#[given(
    expr = "a signed format-1 manifest of product {string} that takes tasks, under key {string} valid from {int} to {int}"
)]
fn given_downgraded(world: &mut ManifestWorld, product: String, keyid: String, from: i64, to: i64) {
    world.source = reading_the_subject(&taking_tasks("start: TASK_START_AUTOMATIC"));
    compile_world(world, &product, "1.2.3");
    let manifest = world.outcome.take().unwrap().expect("compiled");
    // `format` is field 1, so it leads the bytes as a two-byte varint field.
    assert_eq!(manifest[..2], [0x08, 2]);
    world.manifest = [&[0x08, 1], &manifest[2..]].concat();
    sign_world(world, &keyid, from, to);
}

/// Sign `world.manifest` and trust the signing key over `from..to`.
fn sign_world(world: &mut ManifestWorld, keyid: &str, from: i64, to: i64) {
    let signature = sign(&world.manifest, keyid, &key(keyid));
    world.envelope = signed_manifest(&world.manifest, &signature);
    world.trusted = vec![TrustedKey {
        keyid: keyid.to_owned(),
        key: key(keyid).verifying_key(),
        not_before: from,
        not_after: to,
    }];
}

#[given("the manifest is altered after signing")]
fn given_altered(world: &mut ManifestWorld) {
    let signature = sign(&world.manifest, "k1", &key("k1"));
    let mut altered = world.manifest.clone();
    *altered.last_mut().unwrap() ^= 1;
    world.envelope = signed_manifest(&altered, &signature);
}

#[given(expr = "the layer trusts only key {string}")]
fn given_other_key(world: &mut ManifestWorld, keyid: String) {
    world.trusted = vec![TrustedKey {
        keyid: keyid.clone(),
        key: key(&keyid).verifying_key(),
        not_before: 0,
        not_after: i64::MAX,
    }];
}

#[when(expr = "the layer admits it at {int} for product {string} serving {}")]
fn when_admitted(world: &mut ManifestWorld, at: i64, product: String, digest: String) {
    let served = if digest == "its own digest" {
        // A manifest the reader refuses has no digest to read back.
        read_header(&world.manifest)
            .map(|header| header.declaration_digest)
            .unwrap_or_default()
    } else {
        "sha256:0000".to_owned()
    };
    world.admitted =
        Some(admit(&world.envelope, &world.trusted, at, &product, &served).map(|_| ()));
}

#[then("the manifest is admitted")]
fn then_admitted(world: &mut ManifestWorld) {
    world.admitted.as_ref().unwrap().as_ref().expect("admitted");
}

#[then(expr = "the admission is refused as {string}")]
fn then_admission_refused(world: &mut ManifestWorld, reason: String) {
    let error = world.admitted.as_ref().unwrap().as_ref().unwrap_err();
    let named = match error {
        AdmitError::Verify(VerifyError::KeyNotValid { .. }) => "key not valid",
        AdmitError::Verify(VerifyError::UnknownKey(_)) => "unknown key",
        AdmitError::Verify(VerifyError::BadSignature(_)) => "bad signature",
        AdmitError::ProductMismatch { .. } => "product mismatch",
        AdmitError::DigestMismatch { .. } => "digest mismatch",
        AdmitError::Manifest(ManifestError::Undecodable(why)) if why.contains("needs format 2") => {
            "tasks need format 2"
        }
        AdmitError::Manifest(ManifestError::Undecodable(why)) if why.contains("needs format 3") => {
            "subject checks need format 3"
        }
        other => panic!("unexpected refusal {other:?}"),
    };
    assert_eq!(named, reason);
}

#[given(expr = "a document with {string} against admitted product manifests")]
fn given_document(world: &mut ManifestWorld, case: String) {
    world.document = Some(document::fixture(&case));
}

#[when(expr = "the shared document check runs for {string}")]
fn when_document_checked(world: &mut ManifestWorld, phase: String) {
    let phase = match phase.as_str() {
        "admission" => DocumentPhase::Admission,
        "publish" => DocumentPhase::Publish,
        other => panic!("unknown phase {other}"),
    };
    world.checked = Some(world.document.as_ref().unwrap().check(phase));
}

#[then("the document check accepts it")]
fn then_document_accepted(world: &mut ManifestWorld) {
    world
        .checked
        .as_ref()
        .unwrap()
        .as_ref()
        .expect("document accepted");
}

#[then(expr = "the document check refuses it under rule {string}")]
fn then_document_refused(world: &mut ManifestWorld, rule: String) {
    let error = world.checked.as_ref().unwrap().as_ref().unwrap_err();
    let DocumentError::Refused(refusals) = error else {
        panic!("{error}");
    };
    assert!(
        refusals.iter().any(|r| r.rule.as_str() == rule),
        "{refusals:?}"
    );
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/features/automation_manifest.feature"
    );
    ManifestWorld::run(features).await;
}

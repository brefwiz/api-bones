// SPDX-License-Identifier: MIT
//! Documents that take tasks: what compiles, then one case per refusal.

use api_bones_automation::{
    CompileError, CompileInput, DocumentError, DocumentInput, DocumentPhase, ManifestError,
    Refusal, Rule, check_document, compile, read_header,
};
use prost_reflect::{DynamicMessage, prost::Message};
use protox::Compiler;

use crate::resolver::{PATH, Resolver};

const MATCH: &str =
    r#"handles: { labels: "rush" subjects: { kind: "order" } start: TASK_START_AUTOMATIC }"#;
const TRIGGER: &str = r#"trigger: { event: "orders.v1.OrderPlaced" }"#;
const BINDING: &str = r#"inputs: { field: "order_id" task_subject: { kind: "order" } }"#;
const ID_FIELD: &str =
    "string order_id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];";

const CONTRACT: &str = r#"
syntax = "proto3";
package orders.v1;
import "bones/v1/annotations.proto";
import "bones/v1/automation_manifest.proto";

message OrderPlaced {
  option (bones.v1.automation_trigger) = { label: { text: "Order placed" } };
  string order_id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
}
message ShipRequest { string order_id = 1; repeated string order_ids = 2; }
message ShipResponse { string shipment_id = 1; }

service Orders {
  option (bones.v1.automation_templates) = {
    name: "ship_order"
    label: { text: "Ship an order" }
    document: {
      handles: { labels: "rush" subjects: { kind: "order" } start: TASK_START_AUTOMATIC }
      steps: {
        id: "ship"
        action: {
          action: { method: "orders.v1.Orders.Ship" }
          inputs: { field: "order_id" task_subject: { kind: "order" } }
        }
      }
    }
  };
  rpc Ship(ShipRequest) returns (ShipResponse) {
    option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: "orders:ship" };
    option (bones.v1.automation_action) = {
      label: { text: "Ship an order" }
      effect: ACTION_EFFECT_COMPENSABLE
      idempotency: IDEMPOTENCY_MODE_NATURAL
    };
  }
}
"#;

fn mutated(source: &str, from: &str, to: &str) -> String {
    assert!(source.contains(from), "fixture lacks {from:?}");
    source.replacen(from, to, 1)
}

fn with(from: &str, to: &str) -> String {
    mutated(CONTRACT, from, to)
}

/// The contract whose document has a trigger beside its handles.
fn triggered() -> String {
    with(MATCH, &format!("{TRIGGER} {MATCH}"))
}

fn compiled(source: &str) -> Result<Vec<u8>, CompileError> {
    let mut compiler = Compiler::with_file_resolver(Resolver(source.to_owned()));
    compiler.include_imports(true);
    compiler
        .open_file(PATH)
        .unwrap_or_else(|e| panic!("fixture does not compile: {e}\n{source}"));
    compile(&CompileInput {
        descriptor_set: &compiler.encode_file_descriptor_set(),
        sources: &[(PATH.to_owned(), source.as_bytes().to_vec())],
        product: "orders",
        version: "1.2.3",
        commit: "0123456789abcdef0123456789abcdef01234567",
    })
}

#[track_caller]
fn assert_refused(refusals: &[Refusal], rule: Rule, detail: &str) {
    assert!(
        refusals
            .iter()
            .any(|r| r.rule == rule && r.detail.contains(detail)),
        "expected {rule:?} {detail:?}, got {refusals:?}"
    );
}

#[track_caller]
fn refused(source: &str, rule: Rule, detail: &str) {
    match compiled(source) {
        Err(CompileError::Refused(list)) => assert_refused(&list, rule, detail),
        other => panic!("expected {rule:?}, got {other:?}"),
    }
}

/// The compiled manifest and its first template's document.
fn compiled_document(source: &str) -> (Vec<u8>, DynamicMessage) {
    let manifest = compiled(source).expect("the contract compiles");
    let mut compiler = Compiler::with_file_resolver(Resolver(source.to_owned()));
    compiler.include_imports(true);
    compiler.open_file(PATH).expect("the contract compiles");
    let decoded = DynamicMessage::decode(
        compiler
            .descriptor_pool()
            .get_message_by_name("bones.v1.AutomationManifest")
            .expect("manifest message"),
        manifest.as_slice(),
    )
    .expect("the manifest decodes");
    let templates = decoded.get_field_by_name("templates").expect("templates");
    let template = templates.as_list().expect("a list")[0]
        .as_message()
        .expect("a template");
    let document = template
        .get_field_by_name("document")
        .expect("document")
        .as_message()
        .expect("a document")
        .clone();
    (manifest, document)
}

/// The compiled template's document, checked as the layer checks it.
fn admitted(source: &str) -> Result<(), DocumentError> {
    let (manifest, document) = compiled_document(source);
    check(&document.encode_to_vec(), &manifest)
}

/// The message values of a repeated field.
pub(crate) fn messages(message: &DynamicMessage, field: &str) -> Vec<DynamicMessage> {
    let value = message.get_field_by_name(field).expect("field");
    let list = value.as_list().expect("a list");
    list.iter()
        .map(|v| v.as_message().expect("a message").clone())
        .collect()
}

fn message(of: &DynamicMessage, field: &str) -> DynamicMessage {
    let value = of.get_field_by_name(field).expect("field");
    value.as_message().expect("a message").clone()
}

fn product(of: &DynamicMessage) -> String {
    let value = of.get_field_by_name("product").expect("product");
    value.as_str().expect("a string").to_owned()
}

fn check(document: &[u8], manifest: &[u8]) -> Result<(), DocumentError> {
    check_document(&DocumentInput {
        document,
        product: "orders",
        manifests: &[manifest],
        phase: DocumentPhase::Admission,
    })
}

/// Check hand-encoded document bytes, for what proto text cannot say.
#[track_caller]
fn refused_bytes(document: &[u8], detail: &str) {
    let manifest = compiled(CONTRACT).expect("the contract compiles");
    match check(document, &manifest) {
        Err(DocumentError::Refused(list)) => assert_refused(&list, Rule::D7, detail),
        other => panic!("expected D7, got {other:?}"),
    }
}

/// A length-delimited protobuf field shorter than 128 bytes.
fn field(number: u8, body: &[u8]) -> Vec<u8> {
    let length = u8::try_from(body.len()).expect("short field");
    assert!(length < 128);
    [&[number << 3 | 2, length], body].concat()
}

/// Field 9 as a varint, which neither `TaskMatch` nor `SubjectKind` declares.
const UNKNOWN: [u8; 2] = [9 << 3, 1];
/// `TaskMatch.start` as a varint.
const START: u8 = 3 << 3;

#[test]
fn a_document_that_only_handles_tasks_compiles_and_is_admitted() {
    admitted(CONTRACT).unwrap();
}

#[test]
fn a_manifest_with_handles_is_format_2_and_refused_as_format_1() {
    let manifest = compiled(CONTRACT).unwrap();
    assert_eq!(read_header(&manifest).unwrap().format, 2);
    // `format` is field 1, so it leads the bytes as a two-byte varint field.
    assert_eq!(manifest[..2], [0x08, 2]);
    let downgraded = [&[0x08, 1], &manifest[2..]].concat();
    let refusal = read_header(&downgraded).unwrap_err();
    assert!(matches!(&refusal, ManifestError::Undecodable(why) if why.contains("needs format 2")));
}

#[test]
fn a_trigger_naming_the_subject_by_id_or_key_is_accepted() {
    admitted(&triggered()).unwrap();
    let keyed = mutated(
        &triggered(),
        ID_FIELD,
        &ID_FIELD.replace("order_id", "order_key"),
    );
    admitted(&keyed).unwrap();
}

#[test]
fn d1_a_document_needs_a_trigger_or_handles() {
    refused(&with(MATCH, ""), Rule::D1, "neither a trigger nor handles");
}

#[test]
fn d7_a_match_names_a_label_or_a_subject() {
    refused(
        &with(MATCH, "handles: { start: TASK_START_OFFERED }"),
        Rule::D7,
        "no label and no subject",
    );
}

#[test]
fn d7_a_match_says_how_a_run_starts() {
    refused(
        &with(" start: TASK_START_AUTOMATIC", ""),
        Rule::D7,
        "start is unspecified or unknown",
    );
}

#[test]
fn d7_an_unknown_start_is_refused() {
    let task = [field(1, b"rush"), vec![START, 7]].concat();
    refused_bytes(&field(5, &task), "start is unspecified or unknown");
}

#[test]
fn d7_a_label_is_listed_once() {
    refused(
        &with(r#"labels: "rush""#, r#"labels: "rush" labels: "rush""#),
        Rule::D7,
        r#"label "rush" is listed twice"#,
    );
}

#[test]
fn d7_a_subject_kind_is_listed_once() {
    refused(
        &with(
            r#"subjects: { kind: "order" }"#,
            r#"subjects: { kind: "order" } subjects: { kind: "order" }"#,
        ),
        Rule::D7,
        r#"subject kind "order" is listed twice"#,
    );
}

#[test]
fn d7_a_label_is_lower_snake_case() {
    for label in [
        "Rush",
        "rush-order",
        "rush__order",
        "rush_",
        "_rush",
        "1rush",
        "",
    ] {
        refused(
            &with(r#"labels: "rush""#, &format!("labels: \"{label}\"")),
            Rule::D7,
            "is not lower_snake_case",
        );
    }
}

#[test]
fn d7_a_subject_kind_is_lower_snake_case() {
    refused(
        &with(
            r#"subjects: { kind: "order" }"#,
            r#"subjects: { kind: "order" } subjects: { kind: "PurchaseOrder" }"#,
        ),
        Rule::D7,
        "is not lower_snake_case",
    );
}

#[test]
fn d7_any_is_reserved() {
    refused(
        &with(r#"labels: "rush""#, r#"labels: "any""#),
        Rule::D7,
        r#"label "any" is reserved"#,
    );
}

#[test]
fn d7_none_is_reserved() {
    refused(
        &with(
            r#"subjects: { kind: "order" }"#,
            r#"subjects: { kind: "order" } subjects: { kind: "none" }"#,
        ),
        Rule::D7,
        r#"subject kind "none" is reserved"#,
    );
}

#[test]
fn d7_a_document_has_at_most_20_matches() {
    let matches = |count: usize| with(MATCH, &vec![MATCH; count].join("\n"));
    assert!(compiled(&matches(20)).is_ok());
    refused(&matches(21), Rule::D7, "more than 20 matches");
}

#[test]
fn d7_a_match_has_at_most_20_labels() {
    let labels = |count: usize| {
        let list: Vec<String> = (0..count).map(|i| format!("labels: \"l{i}\"")).collect();
        with(r#"labels: "rush""#, &list.join(" "))
    };
    assert!(compiled(&labels(20)).is_ok());
    refused(&labels(21), Rule::D7, "more than 20 labels");
}

#[test]
fn d7_a_match_has_at_most_20_subjects() {
    let subjects = |count: usize| {
        let list: Vec<String> = (1..count)
            .map(|i| format!("subjects: {{ kind: \"k{i}\" }}"))
            .collect();
        with(
            r#"subjects: { kind: "order" }"#,
            &format!("subjects: {{ kind: \"order\" }} {}", list.join(" ")),
        )
    };
    assert!(compiled(&subjects(20)).is_ok());
    refused(&subjects(21), Rule::D7, "more than 20 subject kinds");
}

#[test]
fn d7_a_match_carries_no_unknown_field() {
    let task = [field(1, b"rush"), vec![START, 1], UNKNOWN.to_vec()].concat();
    refused_bytes(&field(5, &task), "TaskMatch carries an unknown field");
}

#[test]
fn d7_a_matched_subject_carries_no_unknown_field() {
    let subject = [field(2, b"order"), UNKNOWN.to_vec()].concat();
    let task = [field(2, &subject), vec![START, 1]].concat();
    refused_bytes(&field(5, &task), "SubjectKind carries an unknown field");
}

#[test]
fn d7_a_bound_subject_carries_no_unknown_field() {
    let kind = field(2, b"order");
    let task = [field(2, &kind), vec![START, 1]].concat();
    let subject = [kind, UNKNOWN.to_vec()].concat();
    let binding = [field(1, b"order_id"), field(6, &subject)].concat();
    let step = [field(1, b"ship"), field(2, &field(2, &binding))].concat();
    let document = [field(5, &task), field(3, &step)].concat();
    refused_bytes(&document, "SubjectKind carries an unknown field");
}

#[test]
fn d8_a_document_with_handles_reads_no_trigger_field() {
    let source = mutated(
        &triggered(),
        BINDING,
        r#"inputs: { field: "order_id" trigger_field: "order_id" }"#,
    );
    refused(&source, Rule::D8, "binds no trigger_field");
}

#[test]
fn d8_a_task_subject_is_in_every_match() {
    let source = with(
        MATCH,
        &format!(r#"{MATCH} handles: {{ labels: "late" start: TASK_START_OFFERED }}"#),
    );
    refused(&source, Rule::D8, "is not a subject of every match");
}

#[test]
fn d8_a_task_subject_needs_handles() {
    refused(
        &with(MATCH, TRIGGER),
        Rule::D8,
        "is not a subject of every match",
    );
}

#[test]
fn d8_a_task_subject_binds_a_singular_string() {
    refused(
        &with(r#"field: "order_id" task"#, r#"field: "order_ids" task"#),
        Rule::D8,
        "is not a singular string",
    );
}

#[test]
fn d8_a_trigger_identifies_each_bound_subject() {
    for field in [
        ID_FIELD.replace("order_id", "purchase_id"),
        ID_FIELD.replace("INTERNAL", "CONFIDENTIAL"),
        ID_FIELD.replace("string", "repeated string"),
        ID_FIELD.replace("string", "int64"),
    ] {
        refused(
            &mutated(&triggered(), ID_FIELD, &field),
            Rule::D8,
            "has no singular PUBLIC or INTERNAL string order_id or order_key",
        );
    }
}

#[test]
fn d8_the_trigger_and_the_subject_are_of_one_product() {
    let source = mutated(
        &triggered(),
        TRIGGER,
        r#"trigger: { product: "billing" event: "billing.v1.Billed" }"#,
    );
    refused(&source, Rule::D8, "are of different products");
}

#[test]
fn m1_a_subject_of_the_declaring_product_leaves_product_empty() {
    let source = with(
        r#"subjects: { kind: "order" }"#,
        r#"subjects: { product: "orders" kind: "order" }"#,
    );
    refused(&source, Rule::M1, "leaves product empty");
}

#[test]
fn the_compiled_manifest_names_the_declaring_product_on_every_subject() {
    let (_, document) = compiled_document(CONTRACT);
    let matched = messages(&messages(&document, "handles")[0], "subjects");
    assert_eq!(product(&matched[0]), "orders");
    let action = message(&messages(&document, "steps")[0], "action");
    let bound = message(&messages(&action, "inputs")[0], "task_subject");
    assert_eq!(product(&bound), "orders");
}

#[test]
fn d8_a_matched_kind_of_another_product_is_not_the_bound_subject() {
    let source = with(
        r#"subjects: { kind: "order" }"#,
        r#"subjects: { product: "billing" kind: "order" }"#,
    );
    refused(&source, Rule::D8, "is not a subject of every match");
}

#[test]
fn m1_a_bound_subject_of_the_declaring_product_leaves_product_empty() {
    let source = with(
        BINDING,
        r#"inputs: { field: "order_id" task_subject: { product: "orders" kind: "order" } }"#,
    );
    refused(&source, Rule::M1, "leaves product empty");
}

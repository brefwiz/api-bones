// SPDX-License-Identifier: MIT
//! Reads marked `bones.v1.subject_check`: what compiles, then one mutation per
//! refusal.

use api_bones_automation::{
    CheckedSurface, CompileError, CompileInput, ManifestError, Refusal, Rule, SurfaceInput,
    check_surface, compile, declaration_digest, read_header,
};
use prost_reflect::DynamicMessage;
use protox::Compiler;

#[path = "subject_checks.rs"]
mod subject_checks;
use subject_checks::CHECKED;

use crate::resolver::{PATH, Resolver};
use crate::task_handles::messages;

const SUBJECT: &str = r#"subject: { kind: "order", field: "order_id" }"#;
const WITHIN: &str = r#"within: { kind: "order_list", field: "list_id" }"#;
const AUTHZ: &str =
    r#"option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: "orders:read" };"#;
const SIGNATURE: &str = "rpc GetOrder(GetOrderRequest) returns (GetOrderResponse)";
const VIEW: &str = "optional string view = 3;";
const ORDER_ID: &str = "string order_id = 1;";

fn with(from: &str, to: &str) -> String {
    assert!(CHECKED.contains(from), "fixture lacks {from:?}");
    CHECKED.replacen(from, to, 1)
}

/// `CHECKED` with a second marked read of `kind`.
fn with_second_read(kind: &str) -> String {
    with(
        "service Orders {",
        &format!(
            r#"service Orders {{
  rpc PeekOrder(GetOrderRequest) returns (GetOrderResponse) {{
    option idempotency_level = NO_SIDE_EFFECTS;
    option (bones.v1.errors) = "NOT_FOUND";
    {AUTHZ}
    option (bones.v1.subject_check) = {{
      subject: {{ kind: "{kind}", field: "order_id" }}
      within: {{ kind: "order_list", field: "list_id" }}
    }};
  }}"#
        ),
    )
}

fn compiler(source: &str) -> Compiler {
    let mut compiler = Compiler::with_file_resolver(Resolver(source.to_owned()));
    compiler.include_imports(true);
    compiler
        .open_file(PATH)
        .unwrap_or_else(|e| panic!("fixture does not compile: {e}\n{source}"));
    compiler
}

fn compiled(source: &str) -> Result<Vec<u8>, CompileError> {
    compile(&CompileInput {
        descriptor_set: &compiler(source).encode_file_descriptor_set(),
        sources: &[(PATH.to_owned(), source.as_bytes().to_vec())],
        product: "orders",
        version: "1.2.3",
        commit: "0123456789abcdef0123456789abcdef01234567",
    })
}

fn checked(source: &str) -> Result<CheckedSurface, CompileError> {
    check_surface(&SurfaceInput {
        descriptor_set: &compiler(source).encode_file_descriptor_set(),
        sources: &[(PATH.to_owned(), source.as_bytes().to_vec())],
    })
}

/// The release and the build refuse `source` alike, under `rule`.
#[track_caller]
fn refused(source: &str, rule: Rule, detail: &str) {
    let (Err(CompileError::Refused(list)), Err(CompileError::Refused(at_build))) =
        (compiled(source), checked(source))
    else {
        panic!("expected {rule:?} at release and build");
    };
    assert_eq!(list, at_build);
    assert!(
        list.iter().any(|r: &Refusal| r.rule == rule
            && r.site.starts_with("subject check orders.v1.Orders.")
            && r.detail.contains(detail)),
        "expected {rule:?} {detail:?}, got {list:?}"
    );
}

fn decoded(source: &str) -> DynamicMessage {
    let manifest = compiled(source).expect("the contract compiles");
    let mut shipped = compiler(source);
    shipped
        .open_file("bones/v1/automation_manifest.proto")
        .expect("the shipped manifest compiles");
    DynamicMessage::decode(
        shipped
            .descriptor_pool()
            .get_message_by_name("bones.v1.AutomationManifest")
            .expect("manifest message"),
        manifest.as_slice(),
    )
    .expect("the manifest decodes")
}

fn text(message: &DynamicMessage, field: &str) -> String {
    let value = message.get_field_by_name(field).expect("field");
    value.as_str().expect("a string").to_owned()
}

#[test]
fn a_marked_read_is_a_surface_on_its_own() {
    let surface = checked(CHECKED).unwrap();
    assert_eq!(surface.subject_checks, ["orders.v1.Orders.GetOrder"]);
    assert_eq!(surface.actions, Vec::<String>::new());
    let manifest = compiled(CHECKED).unwrap();
    assert_eq!(
        read_header(&manifest).unwrap().declaration_digest,
        surface.declaration_digest
    );
}

#[test]
fn a_marked_file_is_in_the_manifest_schema_and_digest() {
    let manifest = decoded(CHECKED);
    let schema = manifest.get_field_by_name("schema").expect("schema");
    let files = messages(schema.as_message().expect("a message"), "file");
    assert!(files.iter().any(|f| text(f, "name") == PATH));
    assert_eq!(
        text(&manifest, "declaration_digest"),
        declaration_digest(&[(PATH.to_owned(), CHECKED.as_bytes().to_vec())])
    );
}

#[test]
fn the_manifest_carries_each_mark_with_its_grants() {
    let checks = messages(&decoded(CHECKED), "subject_checks");
    assert_eq!(checks.len(), 1);
    assert_eq!(text(&checks[0], "method"), "orders.v1.Orders.GetOrder");
    let grants = checks[0].get_field_by_name("grants").expect("grants");
    let grants: Vec<_> = grants
        .as_list()
        .expect("a list")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(grants, ["orders:read"]);
    let declaration = checks[0]
        .get_field_by_name("declaration")
        .expect("declaration");
    let declaration = declaration.as_message().expect("a message");
    let subject = declaration.get_field_by_name("subject").expect("subject");
    assert_eq!(
        text(subject.as_message().expect("a message"), "kind"),
        "order"
    );
}

#[test]
fn a_manifest_with_a_subject_check_is_format_3_and_refused_below_it() {
    let manifest = compiled(CHECKED).unwrap();
    assert_eq!(read_header(&manifest).unwrap().format, 3);
    // `format` is field 1, so it leads the bytes as a two-byte varint field.
    assert_eq!(manifest[..2], [0x08, 3]);
    for format in [1, 2] {
        let downgraded = [&[0x08, format], &manifest[2..]].concat();
        let refusal = read_header(&downgraded).unwrap_err();
        assert!(
            matches!(&refusal, ManifestError::Undecodable(why) if why.contains("needs format 3")),
            "{refusal:?}"
        );
    }
}

#[test]
fn a_mark_without_within_is_accepted() {
    let source =
        with(WITHIN, "").replacen("string list_id = 2;", "optional string list_id = 2;", 1);
    assert!(compiled(&source).is_ok());
}

#[test]
fn a_mark_without_the_authorization_vocabulary_is_refused() {
    let source = r#"
syntax = "proto3";
package orders.v1;
import "bones/v1/subject_check.proto";
message GetOrderRequest { string order_id = 1; }
message GetOrderResponse {}
service Orders {
  rpc GetOrder(GetOrderRequest) returns (GetOrderResponse) {
    option (bones.v1.subject_check) = { subject: { kind: "order", field: "order_id" } };
  }
}
"#;
    assert!(matches!(
        checked(source),
        Err(CompileError::Descriptors(why)) if why.contains("annotations.proto")
    ));
}

#[test]
fn s1_a_mark_names_a_subject() {
    refused(&with(SUBJECT, ""), Rule::S1, "subject is unset");
}

#[test]
fn s1_a_kind_is_a_subject_kind() {
    for kind in ["", "Order", "any", "none"] {
        refused(
            &with(r#"kind: "order","#, &format!("kind: \"{kind}\",")),
            Rule::S1,
            "is not a lower_snake_case subject kind",
        );
    }
    refused(
        &with(r#"kind: "order_list""#, r#"kind: "OrderList""#),
        Rule::S1,
        "is not a lower_snake_case subject kind",
    );
}

#[test]
fn s1_a_field_is_a_singular_string_of_the_request() {
    let missing = with(r#"field: "order_id""#, r#"field: "nope""#);
    for source in [
        missing,
        with(ORDER_ID, "int64 order_id = 1;"),
        with(ORDER_ID, "repeated string order_id = 1;"),
    ] {
        refused(&source, Rule::S1, "is not a singular string field");
    }
}

#[test]
fn s1_a_field_is_no_member_of_a_oneof() {
    refused(
        &with(
            "string order_id = 1;\n  string list_id = 2;",
            "oneof target { string order_id = 1; string list_id = 2; }",
        ),
        Rule::S1,
        "is a member of a oneof",
    );
    assert!(compiled(&with(ORDER_ID, "optional string order_id = 1;")).is_ok());
}

#[test]
fn s1_within_names_another_kind_and_field() {
    refused(
        &with(r#"kind: "order_list""#, r#"kind: "order""#),
        Rule::S1,
        "within names the same kind as subject",
    );
    refused(
        &with(r#"field: "list_id""#, r#"field: "order_id""#),
        Rule::S1,
        "within names the same field as subject",
    );
}

#[test]
fn s1_one_read_checks_a_kind() {
    refused(
        &with_second_read("order"),
        Rule::S1,
        "is already checked by another read",
    );
    let surface = checked(&with_second_read("draft")).unwrap();
    assert_eq!(
        surface.subject_checks,
        ["orders.v1.Orders.GetOrder", "orders.v1.Orders.PeekOrder"]
    );
}

#[test]
fn s2_the_read_is_unary() {
    for (from, to) in [
        ("(GetOrderRequest)", "(stream GetOrderRequest)"),
        ("(GetOrderResponse)", "(stream GetOrderResponse)"),
    ] {
        let source = with(SIGNATURE, &SIGNATURE.replace(from, to));
        refused(&source, Rule::S2, "the RPC is not unary");
    }
}

#[test]
fn s2_the_read_has_no_side_effects() {
    refused(
        &with("option idempotency_level = NO_SIDE_EFFECTS;", ""),
        Rule::S2,
        "idempotency_level is not NO_SIDE_EFFECTS",
    );
}

#[test]
fn s2_the_read_declares_not_found() {
    refused(
        &with(r#"option (bones.v1.errors) = "NOT_FOUND";"#, ""),
        Rule::S2,
        "does not list NOT_FOUND",
    );
}

#[test]
fn s2_the_read_is_not_a_batch() {
    refused(
        &with(
            AUTHZ,
            &format!(r#"{AUTHZ} option (bones.v1.batch_of) = "Get";"#),
        ),
        Rule::S2,
        "the RPC is a batch",
    );
}

#[test]
fn s2_the_read_is_not_a_list() {
    let response = "message GetOrderResponse { string id = 1; }";
    let paged =
        |page: &str| format!("message GetOrderResponse {{ string id = 1; {page} page = 2; }}");
    for source in [
        with(VIEW, "bones.v1.PageRequest page = 3;"),
        with(VIEW, "optional bones.v1.OffsetPageRequest page = 3;"),
        with(response, &paged("bones.v1.PageResponse")),
        with(response, &paged("bones.v1.OffsetPageResponse")),
    ] {
        refused(&source, Rule::S2, "the RPC is a list");
    }
}

#[test]
fn s2_an_unbound_request_field_is_omissible() {
    for field in [
        "string view = 3;",
        "optional string view = 3 [(google.api.field_behavior) = REQUIRED];",
    ] {
        refused(
            &with(VIEW, field),
            Rule::S2,
            r#"request field "view" is bound by no mark and is not optional"#,
        );
    }
}

#[test]
fn s3_the_read_requires_a_scope_of_an_authenticated_caller() {
    for authz in [
        "",
        "option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED };",
        "option (bones.v1.authz) = { kind: AUTHZ_KIND_PUBLIC };",
    ] {
        refused(
            &with(AUTHZ, authz),
            Rule::S3,
            "not AUTHZ_KIND_AUTHENTICATED with a non-empty requires",
        );
    }
}

#[test]
fn s3_the_read_demands_no_consumer_permission() {
    refused(
        &with(
            r#"requires: "orders:read""#,
            r#"requires: "orders:read", consumer_permission: "read""#,
        ),
        Rule::S3,
        "declares a consumer_permission",
    );
}

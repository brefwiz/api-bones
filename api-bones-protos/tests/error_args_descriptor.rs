// SPDX-License-Identifier: MIT
//! The arguments an error enum value declares with `bones.v1.error_args`
//! survive compilation and read back, in order, through descriptor reflection.

use api_bones_protos::error_args::{
    ErrorArgDecl, ErrorArgKind, ErrorArgsError, contract_error_enums, declared_error_args,
};
use prost_reflect::{DescriptorPool, EnumValueDescriptor};

#[path = "../../tests/shared/shipped_resolver.rs"]
mod shipped_resolver;
use shipped_resolver::{CONTRACT, compiler};

fn compile(source: &str) -> DescriptorPool {
    let mut compiler = compiler(source.to_owned(), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    compiler.descriptor_pool()
}

fn value(pool: &DescriptorPool, name: &str) -> EnumValueDescriptor {
    pool.get_enum_by_name("contract.v1.SeatError")
        .expect("error enum")
        .get_value_by_name(name)
        .unwrap_or_else(|| panic!("{name} is not declared"))
}

const ENUM: &str = "syntax = \"proto3\";\npackage contract.v1;\n\
    import \"bones/v1/annotations.proto\";\n\
    enum SeatError {\n\
      SEAT_ERROR_UNSPECIFIED = 0;\n\
      SEAT_ERROR_NO_ARGS = 1;\n\
      SEAT_ERROR_LIMIT = 2 [\n\
        (bones.v1.error_args) = { name: \"limit\" kind: ERROR_ARG_KIND_INT64 },\n\
        (bones.v1.error_args) = { name: \"plan\" kind: ERROR_ARG_KIND_STRING },\n\
        (bones.v1.error_args) = { name: \"ratio\" kind: ERROR_ARG_KIND_DOUBLE },\n\
        (bones.v1.error_args) = { name: \"ends_at\" kind: ERROR_ARG_KIND_TIMESTAMP }\n\
      ];\n\
      SEAT_ERROR_UNKIND = 3 [(bones.v1.error_args) = { name: \"seat\" }];\n\
    }\n";

#[test]
fn declared_arguments_read_back_in_declaration_order_with_their_kinds() {
    let pool = compile(ENUM);
    let declared = declared_error_args(&value(&pool, "SEAT_ERROR_LIMIT")).expect("declared");
    let expected = [
        ("limit", ErrorArgKind::Int64),
        ("plan", ErrorArgKind::String),
        ("ratio", ErrorArgKind::Double),
        ("ends_at", ErrorArgKind::Timestamp),
    ]
    .map(|(name, kind)| ErrorArgDecl {
        name: name.to_owned(),
        kind,
    });
    assert_eq!(declared, expected);
}

#[test]
fn a_value_declaring_nothing_declares_no_arguments() {
    let pool = compile(ENUM);
    assert_eq!(
        declared_error_args(&value(&pool, "SEAT_ERROR_NO_ARGS")),
        Ok(Vec::new())
    );
}

#[test]
fn a_pool_that_does_not_import_the_annotations_declares_no_arguments() {
    let pool = compile(
        "syntax = \"proto3\";\npackage contract.v1;\n\
         enum SeatError { SEAT_ERROR_UNSPECIFIED = 0; SEAT_ERROR_LIMIT = 1; }\n",
    );
    assert_eq!(
        declared_error_args(&value(&pool, "SEAT_ERROR_LIMIT")),
        Ok(Vec::new())
    );
}

#[test]
fn a_declaration_without_a_kind_is_refused_naming_the_value_and_argument() {
    let pool = compile(ENUM);
    let error = declared_error_args(&value(&pool, "SEAT_ERROR_UNKIND")).expect_err("refused");
    assert_eq!(error.value, "contract.v1.SeatError.SEAT_ERROR_UNKIND");
    assert_eq!(error.name, "seat");
    assert_eq!(error.kind, 0);
    assert_eq!(
        error.to_string(),
        "contract.v1.SeatError.SEAT_ERROR_UNKIND: argument `seat` has no valid kind (ErrorArgKind 0)"
    );
}

#[test]
fn an_error_enum_with_an_unkinded_argument_is_refused_with_its_source() {
    let error = contract_error_enums(&compile(ENUM), "contract").expect_err("refused");
    assert!(matches!(error, ErrorArgsError::Declaration { .. }));
    assert_eq!(
        error.to_string(),
        "`contract.v1.SeatError.SEAT_ERROR_UNKIND`"
    );
    let source = core::error::Error::source(&error).expect("a source");
    assert!(source.to_string().contains("has no valid kind"), "{source}");
}

/// `bones.v1.docs_public` survives compilation and reads back through
/// descriptor reflection; a method that does not say `true` declares nothing.
mod docs_public {
    use api_bones_protos::docs_public::declares_docs_public;
    use prost_reflect::{DescriptorPool, MethodDescriptor};

    fn method(pool: &DescriptorPool, name: &str) -> MethodDescriptor {
        pool.get_service_by_name("contract.v1.S")
            .expect("service")
            .methods()
            .find(|m| m.name() == name)
            .unwrap_or_else(|| panic!("{name} is not declared"))
    }

    const SERVICE: &str = "syntax = \"proto3\";\npackage contract.v1;\n\
        import \"bones/v1/annotations.proto\";\n\
        message Req {}\n\
        service S {\n\
          rpc Marked(Req) returns (Req) {\n\
            option (bones.v1.authz) = { kind: AUTHZ_KIND_PUBLIC };\n\
            option (bones.v1.docs_public) = true;\n\
          }\n\
          rpc Declined(Req) returns (Req) {\n\
            option (bones.v1.authz) = { kind: AUTHZ_KIND_PUBLIC };\n\
            option (bones.v1.docs_public) = false;\n\
          }\n\
          rpc Unmarked(Req) returns (Req) {\n\
            option (bones.v1.authz) = { kind: AUTHZ_KIND_PUBLIC };\n\
          }\n\
        }\n";

    #[test]
    fn a_method_marked_true_declares_docs_public() {
        assert!(declares_docs_public(&method(
            &super::compile(SERVICE),
            "Marked"
        )));
    }

    #[test]
    fn a_method_marked_false_or_unmarked_declares_nothing() {
        let pool = super::compile(SERVICE);
        assert!(!declares_docs_public(&method(&pool, "Declined")));
        assert!(!declares_docs_public(&method(&pool, "Unmarked")));
    }

    #[test]
    fn a_pool_that_does_not_import_the_annotations_declares_nothing() {
        let pool = super::compile(
            "syntax = \"proto3\";\npackage contract.v1;\n\
             message Req {}\n\
             service S { rpc Plain(Req) returns (Req); }\n",
        );
        assert!(!declares_docs_public(&method(&pool, "Plain")));
    }
}

// SPDX-License-Identifier: MIT
use crate::generated::bones::sdk::v1::{CallError, DefinitionChange, LocaleList};
use crate::generated::bones::v1::{
    DataClassification, ErrorInfo, FieldDefinition, FieldType, IntegerConstraints, Label,
    TypedValue, field_definition::Constraints,
};
use crate::{fields, locales, refusals, retry};

#[test]
fn a_refusal_answers_its_infos_as_the_core_bounds_them() {
    let info = ErrorInfo {
        code: "WIDGET_LOCKED".to_owned(),
        emitter: "widgets".to_owned(),
        ..Default::default()
    };
    let call = CallError {
        infos: vec![info; 5],
        ..Default::default()
    };
    assert_eq!(refusals::error_infos_of(&call).infos.len(), 4);
    assert_eq!(refusals::error_info_of(&call).info.code, "WIDGET_LOCKED");

    let bare = CallError::default();
    assert!(refusals::error_info_of(&bare).info.as_option().is_none());
    assert_eq!(refusals::violations_of(&bare).violations, []);
    assert!(retry::retry_after_of(&bare).wait.as_option().is_none());

    let throttled = CallError {
        retry_after: buffa::MessageField::some(buffa_types::google::protobuf::Duration {
            seconds: 7,
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(retry::retry_after_of(&throttled).wait.seconds, 7);
}

#[test]
fn the_locale_lists_are_the_core_constants() {
    assert_eq!(
        locales::platform_locales().locales,
        api_bones_i18n::PLATFORM_LOCALES
    );
    assert_eq!(locales::ui_locales().locales, api_bones_i18n::UI_LOCALES);
    assert_eq!(
        locales::kept_locales().locales,
        api_bones_i18n::KEPT_LOCALES
    );
    assert_eq!(
        locales::locale_aliases().aliases.len(),
        api_bones_i18n::ALIASES.len()
    );
    assert_eq!(locales::format_locales().locales["ty-PF"].format, "fr-PF");
    assert_eq!(locales::default_locale(), "en");
}

#[test]
fn tags_match_negotiate_and_canonicalize() {
    assert_eq!(locales::match_locale("en").locale.as_deref(), Some("en"));
    assert_eq!(locales::match_locale("zz").locale, None);
    assert_eq!(locales::negotiate_locale("zz"), "en");
    assert_eq!(locales::canonical_tag("TY_pf").unwrap(), "ty-PF");
    let refused = locales::canonical_tag("!").unwrap_err();
    let wire = api_bones_sdk::__private::encode_call_error(&refused);
    let wire = <CallError as buffa::Message>::decode_from_slice(&wire).unwrap();
    assert_eq!(
        (wire.emitter.as_str(), wire.code.as_str()),
        ("bones", "INVALID_LANGUAGE_TAG")
    );
    let available = LocaleList {
        locales: vec!["fr".to_owned()],
        ..Default::default()
    };
    assert_eq!(
        locales::pick_content_locale("fr-CA", &available, "en"),
        "fr"
    );
}

#[test]
fn an_invalid_definition_is_reported_by_every_field_export() {
    let invalid = FieldDefinition::default();
    assert_ne!(fields::validate_definition(&invalid).violations, []);
    assert!(
        fields::validate_value(&invalid, &TypedValue::default())
            .violation
            .as_option()
            .is_some()
    );
    let change = fields::validate_definition_change(&invalid, &invalid);
    assert_eq!(
        change.change,
        DefinitionChange::DEFINITION_CHANGE_UNSPECIFIED
    );
    assert_ne!(change.violations, []);
}

fn integer_field(label: &str, max: i64) -> FieldDefinition {
    FieldDefinition {
        id: "field-1".to_owned(),
        key: "seats".to_owned(),
        label: buffa::MessageField::some(Label {
            text: label.to_owned(),
            ..Default::default()
        }),
        r#type: FieldType::FIELD_TYPE_INTEGER.into(),
        classification: DataClassification::DATA_CLASSIFICATION_INTERNAL.into(),
        constraints: Some(Constraints::Integer(Box::new(IntegerConstraints {
            max: Some(max),
            ..Default::default()
        }))),
        ..Default::default()
    }
}

fn assert_change(next: &FieldDefinition, expected: DefinitionChange) {
    let result = fields::validate_definition_change(&integer_field("Seats", 100), next);
    assert_eq!(result.change, expected);
    assert_eq!(result.violations, []);
}

#[test]
fn an_identical_definition_is_unchanged() {
    assert_change(
        &integer_field("Seats", 100),
        DefinitionChange::DEFINITION_CHANGE_UNCHANGED,
    );
}

#[test]
fn a_renamed_label_is_compatible() {
    assert_change(
        &integer_field("Places", 100),
        DefinitionChange::DEFINITION_CHANGE_COMPATIBLE,
    );
}

#[test]
fn a_lowered_maximum_is_narrowing() {
    assert_change(
        &integer_field("Seats", 50),
        DefinitionChange::DEFINITION_CHANGE_NARROWING,
    );
}

#[test]
fn a_public_write_proof_answers_from_the_core() {
    use crate::generated::bones::sdk::v1::PublicWriteProofInput;
    use crate::public_write::public_write_proof;

    let input = PublicWriteProofInput {
        rpc: "/x.v1.Public/Book".to_owned(),
        organization: "org".to_owned(),
        idempotency_key: "AAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        difficulty_bits: 8,
        now_unix: 600,
        ..Default::default()
    };
    assert_eq!(public_write_proof(&input).header, "v1.2.AAAAAAAAAIc.");
    let excessive = PublicWriteProofInput {
        difficulty_bits: 25,
        ..input
    };
    assert_eq!(public_write_proof(&excessive).header, "");
}

#[test]
fn only_a_proof_detail_on_failed_precondition_asks_for_a_proof() {
    use crate::generated::bones::sdk::v1::PublicWriteRefusalDetail;
    use crate::public_write::public_write_proof_demand;

    let detail = |code: &str, kind: &str, value: &[u8]| {
        public_write_proof_demand(&PublicWriteRefusalDetail {
            connect_code: code.to_owned(),
            r#type: kind.to_owned(),
            value: value.to_vec(),
            ..Default::default()
        })
    };
    let kind = "envelope.v1.PublicWriteProofRequired";
    let value = [0x08, 8, 0x10, 0xd8, 0x04];
    let demand = detail("failed_precondition", kind, &value);
    assert!(demand.required);
    assert_eq!((demand.difficulty_bits, demand.server_time_unix), (8, 600));
    assert!(!detail("resource_exhausted", kind, &value).required);
    assert!(!detail("failed_precondition", "other.v1.Detail", &value).required);
    assert!(!detail("failed_precondition", kind, &[0x08]).required);
}

#[test]
fn a_public_write_policy_answers_from_the_core() {
    use crate::public_write::public_write_policy;
    use buffa_types::google::protobuf::StringValue;

    let index = public_write_policy(&StringValue::from(
        r#"{"schemaVersion":3,"methods":[
            {"rpc":"/x.v1.Public/Book","procedure":"unary","publicWrite":{"kind":"SUBMISSION",
              "orgField":{"name":"org_id","jsonName":"orgId","number":1},
              "idempotencyKeyField":{"name":"key","jsonName":"key","number":2}}},
            {"rpc":"/x.v1.Public/Status","procedure":"unary","publicWrite":{"kind":"TOKEN_READ",
              "orgField":{"name":"org_id","jsonName":"orgId","number":1}}}
        ]}"#,
    ))
    .unwrap();
    assert_eq!(index.methods.len(), 2);
    let book = &index.methods["/x.v1.Public/Book"];
    assert_eq!(
        (
            book.organization_json_name.as_str(),
            book.idempotency_key_json_name.as_str(),
            book.difficulty_bits
        ),
        ("orgId", "key", 18)
    );
    let status = &index.methods["/x.v1.Public/Status"];
    assert_eq!(
        (
            status.idempotency_key_json_name.as_str(),
            status.difficulty_bits
        ),
        ("", 0)
    );
    assert!(public_write_policy(&StringValue::from(r#"{"methods":[]}"#)).is_err());
}

#[test]
fn a_public_write_key_is_fresh() {
    let key = crate::public_write::public_write_key().unwrap();
    assert_eq!(key.len(), 22);
    assert_ne!(key, crate::public_write::public_write_key().unwrap());
}

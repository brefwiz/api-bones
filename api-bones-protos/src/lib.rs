// SPDX-License-Identifier: MIT
//! Embedded bytes of the api-bones canonical proto shapes.
//!
//! This crate ships the `bones/v1/*.proto` files via `include_bytes!`
//! and exposes a single accessor — [`files`] — that yields
//! `(relative_path, bytes)` pairs ready for staging onto a protoc
//! include path at consumer build time.
//!
//! The bytes need no dependency: this crate is a distribution mechanism for
//! them, and [`delegation_templates`] is the one reader of a compiled
//! descriptor pool it ships. Pair it with any staging
//! library (e.g. [`proto-build-kit`](https://crates.io/crates/proto-build-kit))
//! to assemble a tempdir for codegen tools (connectrpc-build,
//! tonic-prost-build, ...).
//!
//! # Example
//!
//! ```no_run
//! # // We can't actually run this in a doctest because it depends on
//! # // proto-build-kit, but it shows the shape.
//! # mod proto_build_kit {
//! #     pub struct Stager;
//! #     impl Stager {
//! #         pub fn new() -> Self { Self }
//! #         pub fn with<I>(self, _: I) -> Self { self }
//! #         pub fn stage(self) -> Result<tempfile::TempDir, std::io::Error> {
//! #             tempfile::tempdir()
//! #         }
//! #     }
//! # }
//! let staged = proto_build_kit::Stager::new()
//!     .with(api_bones_protos::files())
//!     .stage()
//!     .expect("stage");
//! // Add staged.path() to your protoc include path.
//! ```
//!
//! # What's included
//!
//! The shapes match the proto/bones/v1/ directory in the api-bones
//! repo. See the README for the canonical schema inventory.

pub mod agent_disclosure;
pub mod delegation_templates;
pub mod docs_public;
pub mod error_args;

const PAGINATION_PROTO: &[u8] = include_bytes!("../proto/bones/v1/pagination.proto");
const QUERIES_PROTO: &[u8] = include_bytes!("../proto/bones/v1/queries.proto");
const ERRORS_PROTO: &[u8] = include_bytes!("../proto/bones/v1/errors.proto");
const PLAN_REQUIREMENT_PROTO: &[u8] = include_bytes!("../proto/bones/v1/plan_requirement.proto");
const RATELIMIT_PROTO: &[u8] = include_bytes!("../proto/bones/v1/ratelimit.proto");
const ANNOTATIONS_PROTO: &[u8] = include_bytes!("../proto/bones/v1/annotations.proto");
const AUTOMATION_MANIFEST_PROTO: &[u8] =
    include_bytes!("../proto/bones/v1/automation_manifest.proto");
const DELEGATION_PROTO: &[u8] = include_bytes!("../proto/bones/v1/delegation.proto");
const BATCH_PROTO: &[u8] = include_bytes!("../proto/bones/v1/batch.proto");
const FIELDS_PROTO: &[u8] = include_bytes!("../proto/bones/v1/fields.proto");
const ADDRESS_PROTO: &[u8] = include_bytes!("../proto/bones/v1/address.proto");
const STRUCTURED_DATA_PROTO: &[u8] = include_bytes!("../proto/bones/v1/structured_data.proto");
const STREAM_PROTO: &[u8] = include_bytes!("../proto/bones/v1/stream.proto");
const SUBJECT_CHECK_PROTO: &[u8] = include_bytes!("../proto/bones/v1/subject_check.proto");
const BOUNDARY_PROTO: &[u8] = include_bytes!("../proto/bones/sdk/v1/boundary.proto");
const LIBRARY_PROTO: &[u8] = include_bytes!("../proto/bones/sdk/v1/library.proto");
const FIELD_BEHAVIOR_PROTO: &[u8] = include_bytes!("../vendor/google/api/field_behavior.proto");

/// Yield `(relative_path, bytes)` pairs for every `bones/v1/*.proto`
/// file shipped by this crate, plus the vendored
/// `google/api/field_behavior.proto` the bones protos are used alongside.
///
/// `relative_path` is the protoc-style import path consumers use
/// (`bones/v1/pagination.proto`, etc.). The order of the iterator is
/// stable but unspecified — consumers should not rely on it.
pub fn files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    [
        ("bones/v1/pagination.proto", PAGINATION_PROTO),
        ("bones/v1/queries.proto", QUERIES_PROTO),
        ("bones/v1/errors.proto", ERRORS_PROTO),
        ("bones/v1/plan_requirement.proto", PLAN_REQUIREMENT_PROTO),
        ("bones/v1/ratelimit.proto", RATELIMIT_PROTO),
        ("bones/v1/annotations.proto", ANNOTATIONS_PROTO),
        (
            "bones/v1/automation_manifest.proto",
            AUTOMATION_MANIFEST_PROTO,
        ),
        ("bones/v1/delegation.proto", DELEGATION_PROTO),
        ("bones/v1/stream.proto", STREAM_PROTO),
        ("bones/v1/subject_check.proto", SUBJECT_CHECK_PROTO),
        ("bones/v1/address.proto", ADDRESS_PROTO),
        ("bones/v1/structured_data.proto", STRUCTURED_DATA_PROTO),
        ("bones/v1/batch.proto", BATCH_PROTO),
        ("bones/v1/fields.proto", FIELDS_PROTO),
        ("bones/sdk/v1/boundary.proto", BOUNDARY_PROTO),
        ("bones/sdk/v1/library.proto", LIBRARY_PROTO),
        ("google/api/field_behavior.proto", FIELD_BEHAVIOR_PROTO),
    ]
    .into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_seventeen_files() {
        let v: Vec<_> = files().collect();
        assert_eq!(v.len(), 17);
    }

    #[test]
    fn address_proto_declares_postal_address_without_label() {
        let (_, bytes) = files()
            .find(|(p, _)| *p == "bones/v1/address.proto")
            .expect("address.proto shipped");
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.contains("message PostalAddress"));
        for f in [
            "line1",
            "line2",
            "locality",
            "region",
            "postal_code",
            "country",
        ] {
            assert!(
                text.contains(&format!("optional string {f} =")),
                "missing {f}"
            );
        }
        assert!(!text.contains("label"));
    }

    #[test]
    fn structured_data_proto_declares_fragment_envelope() {
        let (_, bytes) = files()
            .find(|(p, _)| *p == "bones/v1/structured_data.proto")
            .expect("structured_data.proto shipped");
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.contains("message StructuredDataFragment"));
        assert!(text.contains("string json_ld = 1;"));
        assert!(text.contains("bool indexable = 2;"));
    }

    #[test]
    fn structured_data_proto_declares_event_twin() {
        let (_, bytes) = files()
            .find(|(p, _)| *p == "bones/v1/structured_data.proto")
            .expect("structured_data.proto shipped");
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.contains("message StructuredEvent"));
        for f in [
            "string id = 1;",
            "string organizer_org_id = 2;",
            "google.protobuf.Timestamp demand_closes_at = 3;",
            "int32 remaining_attendee_capacity = 4;",
            "StructuredEventStatus status = 5;",
            "repeated google.protobuf.Timestamp previous_starts_at = 6;",
            "optional string series_id = 7;",
            "bool is_accessible_for_free = 8;",
            "STRUCTURED_EVENT_STATUS_UNSPECIFIED = 0;",
            "STRUCTURED_EVENT_STATUS_SCHEDULED = 1;",
            "STRUCTURED_EVENT_STATUS_CANCELLED = 2;",
            "STRUCTURED_EVENT_STATUS_RESCHEDULED = 3;",
        ] {
            assert!(text.contains(f), "missing {f}");
        }
    }

    #[test]
    fn relative_paths_are_unique() {
        let mut paths: Vec<_> = files().map(|(p, _)| p).collect();
        let n = paths.len();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), n, "duplicate relative paths in files()");
    }

    #[test]
    fn every_file_has_non_empty_bytes() {
        for (path, bytes) in files() {
            assert!(!bytes.is_empty(), "{path} embeds empty bytes");
        }
    }

    #[test]
    fn boundary_proto_declares_expected_messages() {
        let body = std::str::from_utf8(BOUNDARY_PROTO).expect("utf8");
        for msg in [
            "message CallError",
            "message PageFailure",
            "message Page",
            "message BatchChunk",
            "message BatchResult",
            "message Credential",
            "message CredentialAnswer",
            "message SpanStart",
            "message SpanStarted",
            "message SpanEnd",
            "message AttributeValue",
            "message BuildInfo",
            "message CookieJarState",
        ] {
            assert!(body.contains(msg), "boundary.proto missing `{msg}`");
        }
    }

    #[test]
    fn library_proto_declares_expected_messages() {
        let body = std::str::from_utf8(LIBRARY_PROTO).expect("utf8");
        for msg in [
            "message LocaleList",
            "message LocaleAliases",
            "message FormatLocale ",
            "message FormatLocales",
            "message LocaleMatch",
            "message ErrorInfos",
            "message ErrorInfoOf",
            "message Violations",
            "message ViolationOf",
            "message RetryAfter",
            "enum DefinitionChange ",
            "message DefinitionChangeResult",
            "message MatchLocaleArgs",
            "message NegotiateLocaleArgs",
            "message CanonicalTagArgs",
            "message PickContentLocaleArgs",
            "message ValidateValueArgs",
            "message ValidateDefinitionChangeArgs",
        ] {
            assert!(body.contains(msg), "library.proto missing `{msg}`");
        }
    }

    #[test]
    fn pagination_proto_declares_expected_messages() {
        let body = std::str::from_utf8(PAGINATION_PROTO).expect("utf8");
        for msg in [
            "message PageRequest",
            "message PageResponse",
            "message Total",
            "message OffsetPageRequest",
            "message OffsetPageResponse",
        ] {
            assert!(body.contains(msg), "pagination.proto missing `{msg}`");
        }
    }

    #[test]
    fn offset_page_response_declares_revision() {
        let body = std::str::from_utf8(PAGINATION_PROTO).expect("utf8");
        assert!(
            body.contains(
                "string revision = 5 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];"
            ),
            "pagination.proto missing the page revision field"
        );
    }

    #[test]
    fn annotations_proto_declares_authz_option() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("AuthzRule authz = 5102348;"),
            "annotations.proto missing the authz method option"
        );
        for value in [
            "AUTHZ_KIND_UNSPECIFIED",
            "AUTHZ_KIND_AUTHENTICATED",
            "AUTHZ_KIND_PUBLIC",
        ] {
            assert!(body.contains(value), "annotations.proto missing `{value}`");
        }
    }

    #[test]
    fn annotations_proto_declares_service_capability_option() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("extend google.protobuf.ServiceOptions"),
            "annotations.proto missing the service-options extension"
        );
        assert!(
            body.contains("string capability = 5102349;"),
            "annotations.proto missing the provider capability option"
        );
    }

    /// Authority is capability, not principal class. A service-vs-user
    /// axis cannot describe a delegated token (user subject, service
    /// actor, simultaneously), so a class gate on one can only be made
    /// permissive rather than correct. The old names may still appear
    /// in `reserved` declarations (so their numbers can never be
    /// reused), but must never be declared as live enum values again.
    #[test]
    fn annotations_proto_carries_no_principal_class_axis() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        for banned in ["AUTHZ_KIND_SERVICE", "AUTHZ_KIND_USER"] {
            for live_declaration in [format!("{banned} = "), format!("{banned}=")] {
                assert!(
                    !body.contains(&live_declaration),
                    "annotations.proto reintroduces the principal-class gate `{banned}` as a \
                     live enum value; authority belongs in AuthzRule.requires"
                );
            }
        }
    }

    /// The numbers `AUTHZ_KIND_SERVICE` (1) and `AUTHZ_KIND_USER` (2)
    /// previously occupied must be `reserved`, not recycled. A vendored
    /// copy of this proto that still declares the old principal-class
    /// enum encodes `kind` as one of these two numbers on the wire; if
    /// a live value were ever assigned to either number, that stale
    /// vendor would silently resolve to it instead of failing closed.
    #[test]
    fn annotations_proto_reserves_the_recycled_principal_class_numbers() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("reserved 1, 2;"),
            "annotations.proto must reserve the recycled AuthzKind numbers 1 and 2"
        );
        assert!(
            body.contains(r#"reserved "AUTHZ_KIND_SERVICE", "AUTHZ_KIND_USER";"#),
            "annotations.proto must reserve the recycled AuthzKind names"
        );
    }

    #[test]
    fn annotations_proto_declares_the_requires_capability_field() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated string requires = 3;"),
            "annotations.proto missing the requires capability field"
        );
    }

    /// A dependency is a name plus the authority the service intends to
    /// exercise against it. A bare name cannot be reconciled into a grant, so
    /// whatever reconciles one would have to read a second document, and a
    /// service admitted on a reachable-but-ungranted dependency reports itself
    /// able to serve and fails its first real call.
    #[test]
    fn annotations_proto_declares_capability_dependencies_with_their_authority() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated RequiredCapability required_capabilities = 5102350;"),
            "annotations.proto must carry dependencies as named asks, not bare names"
        );
        assert!(
            body.contains("message RequiredCapability"),
            "annotations.proto missing the RequiredCapability message"
        );
        for field in ["string name = 1;", "repeated string scopes = 2;"] {
            assert!(body.contains(field), "RequiredCapability missing `{field}`");
        }
    }

    /// What a service serves is plural because one surface may serve several
    /// allocated names, and because an entitlement may leave only a subset of
    /// them live at a given moment.
    #[test]
    fn annotations_proto_declares_provided_capabilities() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated string provided_capabilities = 5102351;"),
            "annotations.proto missing the provided capabilities option"
        );
    }

    /// The identifiers a contract defines are for machines; the person who
    /// grants them reads labels. A provider declares the label beside what
    /// it defines, in the contract, so no consumer keeps a map from
    /// identifier to text.
    #[test]
    fn annotations_proto_declares_capability_and_permission_labels() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated CapabilityLabel capability_labels = 5102352;"),
            "annotations.proto missing the capability_labels service option"
        );
        assert!(
            body.contains("repeated PermissionLabel permission_labels = 5102353;"),
            "annotations.proto missing the permission_labels service option"
        );
        for msg in [
            "message Label",
            "message CapabilityLabel",
            "message PermissionLabel",
        ] {
            assert!(body.contains(msg), "annotations.proto missing `{msg}`");
        }
        for field in [
            "string text = 1;",
            "map<string, string> translations = 2;",
            "string name = 1;",
            "string scope = 1;",
            "Label label = 2;",
        ] {
            assert!(
                body.contains(field),
                "annotations.proto label messages missing `{field}`"
            );
        }
    }

    /// The existing capability service-option numbers must stay put: a
    /// renumber would silently change the wire meaning for every already
    /// compiled provider.
    #[test]
    fn annotations_proto_keeps_the_existing_capability_option_numbers() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        for line in [
            "string capability = 5102349;",
            "repeated RequiredCapability required_capabilities = 5102350;",
            "repeated string provided_capabilities = 5102351;",
            "repeated CapabilityLabel capability_labels = 5102352;",
            "repeated PermissionLabel permission_labels = 5102353;",
            "repeated BrokerScope provided_broker_scopes = 5102354;",
            "CapabilityAudience capability_audience = 5102355;",
            "repeated CapabilityScopes capability_scopes = 5102356;",
            "repeated AttributeDimension attributes = 5102358;",
            "repeated ApprovalCapability approval_capabilities = 5102376;",
            "repeated string invitation_reference_namespaces = 5102381;",
            "repeated EnforcedPermission enforced_permissions = 5102384;",
            "repeated DefaultRole default_roles = 5102386;",
            "repeated string relay_only_capabilities = 5102392;",
            "string consumer_permission = 4;",
            "repeated string admits = 5;",
            "bool owner_relayed_person = 6;",
            "McpProjection mcp = 5102359;",
            "string attr = 5102360;",
        ] {
            assert!(body.contains(line), "annotations.proto missing `{line}`");
        }
    }

    /// The delegation template option number is pinned where it is declared.
    #[test]
    fn delegation_proto_declares_the_delegation_templates_option() {
        let body = std::str::from_utf8(DELEGATION_PROTO).expect("utf8");
        for line in [
            "extend google.protobuf.ServiceOptions {",
            "repeated DelegationTemplate delegation_templates = 5102374;",
            "message DelegationTemplate {",
            "import \"bones/v1/annotations.proto\";",
        ] {
            assert!(body.contains(line), "delegation.proto missing `{line}`");
        }
    }

    /// A capability over events serves no RPC, so its scope cannot come from
    /// `requires`. The contract declares it beside the capability it belongs
    /// to; grant class and enforcer are derivable, so the entry carries
    /// neither.
    #[test]
    fn annotations_proto_declares_provided_broker_scopes() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated BrokerScope provided_broker_scopes = 5102354;"),
            "annotations.proto missing the provided_broker_scopes service option"
        );
        let msg = body
            .split("message BrokerScope {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("BrokerScope message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            [
                "string capability = 1;",
                "string scope = 2;",
                "string implied_by = 3;"
            ],
            "BrokerScope is exactly {{capability, scope, implied_by}}"
        );
    }

    /// An approval capability is a provided capability plus its human label;
    /// the capability name is the action class, so the entry carries no second
    /// name. One service flags several, so the option is repeated.
    #[test]
    fn annotations_proto_declares_approval_capabilities() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated ApprovalCapability approval_capabilities = 5102376;"),
            "annotations.proto missing the approval_capabilities service option"
        );
        let msg = body
            .split("message ApprovalCapability {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ApprovalCapability message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            ["string capability = 1;", "Label label = 2;"],
            "ApprovalCapability is exactly {{capability, label}}"
        );
    }

    /// A default role states which platform roles include it in its sixth
    /// field; a drifted number or type changes wire meaning.
    #[test]
    fn annotations_proto_declares_the_default_role_fields() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let msg = body
            .split("message DefaultRole {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("DefaultRole message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            [
                "string name = 1;",
                "Label label = 2;",
                "repeated string groups = 3;",
                "repeated string includes = 4;",
                "repeated string consumed_groups = 5;",
                "CapabilityAudience audience = 6;",
            ],
            "DefaultRole field set drifted"
        );
    }

    /// A contract with default roles declares no capability audience, so the
    /// relay-only property of a group has its own option; it grants nothing.
    #[test]
    fn annotations_proto_states_the_relay_only_capability_rules() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let header = body
            .split("// `bones.v1.relay_only_capabilities` marks a capability")
            .nth(1)
            .and_then(|rest| rest.split("// `bones.v1.default_roles` declares").next())
            .expect("relay_only_capabilities header");
        for rule in [
            "The option grants the capability to nobody",
            "it is not a capability the contract provides",
            "it is listed twice",
        ] {
            assert!(header.contains(rule), "header missing rule `{rule}`");
        }
    }

    /// The audiences a default role admits, the capability audiences refused
    /// beside default roles and the groups an audience may not reach are stated
    /// rules.
    #[test]
    fn annotations_proto_states_the_default_role_audience_rules() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let header = body
            .split("// `bones.v1.default_roles` declares the roles")
            .nth(1)
            .and_then(|rest| rest.split("// `bones.v1.attributes` declares").next())
            .expect("default_roles header");
        for rule in [
            "unset, or CAPABILITY_AUDIENCE_UNSPECIFIED -> admin\n",
            "CAPABILITY_AUDIENCE_MEMBERS               -> admin, member\n",
            "CAPABILITY_AUDIENCE_EVERYONE              -> admin, member, viewer\n",
            "CAPABILITY_AUDIENCE_MEMBERS_RELAYED included;",
            "counting the\n//       includes roles declare and not the one an audience adds;",
            "D12: a role's `audience` is other than CAPABILITY_AUDIENCE_UNSPECIFIED,\n\
             //       CAPABILITY_AUDIENCE_MEMBERS or CAPABILITY_AUDIENCE_EVERYONE;",
            "D13: a role whose `audience` is CAPABILITY_AUDIENCE_MEMBERS or\n\
             //       CAPABILITY_AUDIENCE_EVERYONE holds, through `groups`, an include or a\n\
             //       consumed group, a CAPABILITY_AUDIENCE_PURCHASERS group, a\n\
             //       CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS group or a group\n\
             //       conferring a service-only `svc:` scope.",
        ] {
            assert!(header.contains(rule), "header missing rule `{rule}`");
        }
    }

    /// The refusal rules are stated in the file header for the compiler and
    /// the static check to apply identically; dropping one would let a
    /// validator drift from the vocabulary.
    #[test]
    fn annotations_proto_states_the_approval_capability_refusals() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let header = body
            .split("// `bones.v1.approval_capabilities` flags")
            .nth(1)
            .and_then(|rest| rest.split("// `bones.v1.capability_audience`").next())
            .expect("approval_capabilities header");
        for rule in [
            "its `capability` is not one the contract provides",
            "its `label` is absent, or its `label.text` is empty or only whitespace",
            "two entries name the same capability",
        ] {
            assert!(header.contains(rule), "header missing refusal `{rule}`");
        }
    }

    /// A permission group is a capability and the scopes it confers; one
    /// service declares several, so the option is repeated.
    #[test]
    fn annotations_proto_declares_capability_scopes() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("repeated CapabilityScopes capability_scopes = 5102356;"),
            "annotations.proto missing the capability_scopes service option"
        );
        let msg = body
            .split("message CapabilityScopes {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("CapabilityScopes message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            ["string capability = 1;", "repeated string scopes = 2;"],
            "CapabilityScopes is exactly {{capability, scopes[]}}"
        );
    }

    /// The attribute dimension and MCP projection messages carry exactly the
    /// fields the contract fixes; a drifted field number changes wire meaning.
    #[test]
    fn annotations_proto_declares_attribute_and_mcp_messages() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        for (name, expected) in [
            (
                "message AttributeDimension {",
                &[
                    "string name = 1;",
                    "AttributeType type = 2;",
                    "AttributePolarity polarity = 3;",
                    "AttributeMatching matching = 4;",
                    "string separator = 5;",
                    "Label label = 6;",
                ][..],
            ),
            (
                "message McpProjection {",
                &[
                    "reserved 1;",
                    "reserved \"shape\";",
                    "string title = 2;",
                    "bool additive = 3;",
                ][..],
            ),
        ] {
            let msg = body
                .split(name)
                .nth(1)
                .and_then(|rest| rest.split("\n}").next())
                .expect("message");
            let fields: Vec<&str> = msg
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .collect();
            assert_eq!(fields, expected, "{name} field set drifted");
        }
        for value in [
            "ATTRIBUTE_TYPE_UNSPECIFIED = 0;",
            "ATTRIBUTE_POLARITY_UNSPECIFIED = 0;",
            "ATTRIBUTE_MATCHING_UNSPECIFIED = 0;",
            "CALL_SHAPE_UNSPECIFIED = 0;",
        ] {
            assert!(body.contains(value), "annotations.proto missing `{value}`");
        }
    }

    /// Absence of the option must read as "never part of a default grant":
    /// the zero value is UNSPECIFIED, and no other value may take number 0,
    /// since an unset enum option decodes to it.
    #[test]
    fn annotations_proto_declares_capability_audience() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        assert!(
            body.contains("CapabilityAudience capability_audience = 5102355;"),
            "annotations.proto missing the capability_audience service option"
        );
        let msg = body
            .split("enum CapabilityAudience {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("CapabilityAudience enum");
        let values: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            values,
            [
                "CAPABILITY_AUDIENCE_UNSPECIFIED = 0;",
                "CAPABILITY_AUDIENCE_ADMINISTRATORS = 1;",
                "CAPABILITY_AUDIENCE_MEMBERS = 2;",
                "CAPABILITY_AUDIENCE_EVERYONE = 3;",
                "CAPABILITY_AUDIENCE_MEMBERS_RELAYED = 4;",
                "CAPABILITY_AUDIENCE_PLATFORM_OPERATORS = 5;",
                "CAPABILITY_AUDIENCE_PURCHASERS = 6;",
                "CAPABILITY_AUDIENCE_ORGANIZATION_PEOPLE = 7;",
                "CAPABILITY_AUDIENCE_ORGANIZATION_ADMINISTRATORS = 8;",
            ],
            "CapabilityAudience values and numbers are fixed"
        );
    }

    /// Every service-option number is unique: a collision makes two options
    /// one wire field. Nothing compiles this proto in this crate's CI, so this
    /// is the only guard. Every declaration in the block must carry a number,
    /// so an unparsed line cannot slip past the check.
    #[test]
    fn annotations_proto_service_option_numbers_are_unique() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let ext = body
            .split("extend google.protobuf.ServiceOptions {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ServiceOptions extension block");
        let mut numbers: Vec<u32> = ext
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .map(|l| {
                l.strip_suffix(';')
                    .and_then(|decl| decl.rsplit_once(" = "))
                    .and_then(|(_, n)| n.trim().parse().ok())
                    .unwrap_or_else(|| panic!("service option without a field number: `{l}`"))
            })
            .collect();
        assert!(!numbers.is_empty(), "no service options parsed");
        let total = numbers.len();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), total, "duplicate service option number");
    }

    /// The automation surface is declared with these options and no second
    /// form; a drifted number changes what every declaring product means.
    #[test]
    fn annotations_proto_declares_the_automation_surface_options() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        for line in [
            "AutomationAction automation_action = 5102364;",
            "string batch_of = 5102367;",
            "bool idempotency_key = 5102375;",
            "bool docs_public = 5102382;",
            "AutomationTrigger automation_trigger = 5102363;",
            "DataClassification classification = 5102365;",
            "string meaning = 5102368;",
            "string instance_of = 5102369;",
            "string defaulted_from = 5102370;",
            "string list_stream_of = 5102371;",
            "string nested_write_of = 5102373;",
            "ValueFormat format = 5102377;",
            "FieldReference references = 5102378;",
            "string guard_factory = 5102383;",
            "bool permission_key = 5102385;",
            "bool omit_from_print = 5102387;",
            "bool translatable = 5102388;",
            "AgentDisclosure agent_disclosure = 5102390;",
            "bool output_only = 5102379;",
            "repeated ErrorArgDeclaration error_args = 5102380;",
        ] {
            assert!(body.contains(line), "annotations.proto missing `{line}`");
        }
    }

    /// The rules a checker and the MCP projection apply to agent disclosure
    /// are stated in the shipped file, the one place both read them from.
    #[test]
    fn annotations_proto_states_the_agent_disclosure_rules() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        for line in [
            "Field option number 5102390 reserved for FieldOptions.agent_disclosure.",
            "`{}`, `requires: \"\"` and `open: false` declare nothing",
            "//   M1. a reached field is unclassified, as C1 defines it;",
            "//   M2. a reached DATA_CLASSIFICATION_CONFIDENTIAL field declares no",
            "or DATA_CLASSIFICATION_RESTRICTED for a field that must never be",
            "//   M3. a reached DATA_CLASSIFICATION_RESTRICTED field carries",
            "//   M4. a reached field's `requires` names a scope the service does not declare",
            "//   M5. a reached field is `debug_redact`.",
            "// and may not set `additive`.",
            "//                          must be empty unless the delegation's operations",
            "//                          include that scope, or the call is refused.",
            "// At run time, on a delegated call, the serving side hides every RESTRICTED",
            "// field, every unclassified field, every CONFIDENTIAL field that declares no",
            "// `agent_disclosure`, and every `requires` field whose scope the delegation",
            "// lacks. It refuses the call when any reached request field among those is",
            "// non-empty: a value the agent may not receive is a value it may not filter or",
            "Illegal on a\n  // NO_SIDE_EFFECTS RPC.",
        ] {
            assert!(body.contains(line), "annotations.proto missing `{line}`");
        }
    }

    /// The field options carry numbers of their own: a meaning that shared
    /// the classification's number would read one as the other.
    #[test]
    fn annotations_proto_field_option_numbers_are_distinct() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let ext = body
            .split("extend google.protobuf.FieldOptions {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("FieldOptions extension block");
        let mut numbers: Vec<u32> = ext
            .lines()
            .map(str::trim)
            .filter(|l| l.ends_with(';') && !l.starts_with("//"))
            .map(|l| {
                l.strip_suffix(';')
                    .and_then(|decl| decl.rsplit_once(" = "))
                    .and_then(|(_, n)| n.trim().parse().ok())
                    .unwrap_or_else(|| panic!("field option without a number: `{l}`"))
            })
            .collect();
        numbers.sort_unstable();
        assert_eq!(
            numbers,
            [
                5_102_360, 5_102_365, 5_102_368, 5_102_370, 5_102_372, 5_102_373, 5_102_377,
                5_102_378, 5_102_383, 5_102_385, 5_102_387, 5_102_388, 5_102_390
            ]
        );
    }

    /// The unclassified state is zero, so an absent option and an explicit
    /// UNSPECIFIED read the same, and no classified value can take it.
    #[test]
    fn annotations_proto_keeps_unclassified_distinguishable() {
        let body = std::str::from_utf8(ANNOTATIONS_PROTO).expect("utf8");
        let values: Vec<&str> = body
            .split("enum DataClassification {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("DataClassification enum")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            values,
            [
                "DATA_CLASSIFICATION_UNSPECIFIED = 0;",
                "DATA_CLASSIFICATION_PUBLIC = 1;",
                "DATA_CLASSIFICATION_INTERNAL = 2;",
                "DATA_CLASSIFICATION_CONFIDENTIAL = 3;",
                "DATA_CLASSIFICATION_RESTRICTED = 4;",
            ],
            "DataClassification values and numbers are fixed"
        );
    }

    /// An action is an RPC of the declaring product and nothing else, so the
    /// vocabulary names no dispatcher kind a raw call could be declared as.
    #[test]
    fn automation_vocabulary_names_no_generic_dispatcher() {
        for (path, bytes) in [
            ("annotations.proto", ANNOTATIONS_PROTO),
            ("automation_manifest.proto", AUTOMATION_MANIFEST_PROTO),
        ] {
            let body = std::str::from_utf8(bytes).expect("utf8");
            let declarations: Vec<&str> = body
                .lines()
                .map(str::trim)
                .filter(|l| !l.starts_with("//"))
                .collect();
            for banned in [
                "dispatcher",
                "raw_http",
                "shell",
                "sql",
                "RAW_",
                "SHELL",
                "SQL",
            ] {
                assert!(
                    !declarations.iter().any(|l| l.contains(banned)),
                    "{path} declares `{banned}`"
                );
            }
        }
    }

    #[test]
    fn automation_manifest_proto_declares_the_manifest_contract() {
        let body = std::str::from_utf8(AUTOMATION_MANIFEST_PROTO).expect("utf8");
        assert!(
            body.contains("repeated AutomationTemplate automation_templates = 5102366;"),
            "automation_manifest.proto missing the automation_templates service option"
        );
        assert!(
            body.contains("import \"bones/v1/annotations.proto\";"),
            "automation_manifest.proto must reuse the annotations vocabulary"
        );
        for msg in [
            "message AutomationManifest {",
            "message SignedAutomationManifest {",
            "message AutomationTemplate {",
            "message AutomationDocument {",
            "message Step {",
            "message InputBinding {",
            "message Parameter {",
            "message ManifestSubjectCheck {",
        ] {
            assert!(
                body.contains(msg),
                "automation_manifest.proto missing `{msg}`"
            );
        }
        let manifest: Vec<&str> = body
            .split("message AutomationManifest {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("AutomationManifest message")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            manifest,
            [
                "uint32 format = 1;",
                "string product = 2;",
                "string version = 3;",
                "string commit = 4;",
                "string declaration_digest = 5;",
                "repeated ManifestTrigger triggers = 6;",
                "repeated ManifestAction actions = 7;",
                "repeated AutomationTemplate templates = 8;",
                "google.protobuf.FileDescriptorSet schema = 9;",
                "repeated ManifestSubjectCheck subject_checks = 10;",
            ],
            "AutomationManifest field set drifted"
        );
    }

    /// The field numbers are the wire contract the hand-written codecs in
    /// the Rust and TypeScript packages encode against.
    #[test]
    fn errors_proto_declares_error_info() {
        let body = std::str::from_utf8(ERRORS_PROTO).expect("utf8");
        let msg = body
            .split("message ErrorInfo {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ErrorInfo message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            [
                "string code = 1;",
                "string emitter = 2;",
                "reserved 3;",
                "reserved \"emitter_version\";",
                "map<string, ErrorArg> args = 4;"
            ],
            "ErrorInfo is exactly {{code, emitter, args}}, with field 3 reserved"
        );
    }

    /// The oneof member numbers and the `args` field numbers are the wire
    /// contract the hand-written codecs encode against.
    #[test]
    fn errors_proto_declares_error_arg() {
        let body = std::str::from_utf8(ERRORS_PROTO).expect("utf8");
        let msg = body
            .split("message ErrorArg {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ErrorArg message");
        let fields: Vec<&str> = msg
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect();
        assert_eq!(
            fields,
            [
                "oneof value {",
                "string string = 1 [json_name = \"stringValue\"];",
                "int64 int64 = 2 [json_name = \"int64Value\"];",
                "double double = 3 [json_name = \"doubleValue\"];",
                "google.protobuf.Timestamp timestamp = 4 [json_name = \"timestampValue\"];",
                "}"
            ],
            "ErrorArg is exactly the four-member value oneof"
        );
        let failure = body
            .split("message ValidationFailure {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ValidationFailure message");
        assert!(
            failure.contains("map<string, ErrorArg> args = 4;"),
            "ValidationFailure carries args as field 4"
        );
    }

    #[test]
    fn queries_proto_declares_filter_op_enum() {
        let body = std::str::from_utf8(QUERIES_PROTO).expect("utf8");
        assert!(
            body.contains("enum FilterOp"),
            "queries.proto missing FilterOp enum"
        );
        assert!(
            body.contains("FILTER_OP_EQ"),
            "queries.proto missing FILTER_OP_EQ"
        );
    }
}

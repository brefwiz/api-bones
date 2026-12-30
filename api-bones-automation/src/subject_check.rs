// SPDX-License-Identifier: MIT
//! The rules a marked read keeps: S1-S3 of `bones/v1/subject_check.proto`.

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MethodDescriptor};

use crate::batch_of::{NO_SIDE_EFFECTS, declares_error, idempotency_level};
use crate::compile::{
    AUTHZ_KIND_AUTHENTICATED, Rule, enum_number, is_lower_snake_case, requires, string, sub,
};

/// The method option that marks a read.
pub(crate) const EXTENSION: &str = "bones.v1.subject_check";

/// The enum number of `google.api.FieldBehavior.REQUIRED`.
const REQUIRED: i32 = 2;

/// The messages that make an RPC paged, on its request or its response.
const PAGES: [&str; 4] = [
    "bones.v1.PageRequest",
    "bones.v1.OffsetPageRequest",
    "bones.v1.PageResponse",
    "bones.v1.OffsetPageResponse",
];

/// A read a product marked as the check of a subject kind.
pub(crate) struct Mark {
    pub(crate) descriptor: MethodDescriptor,
    pub(crate) declaration: DynamicMessage,
    pub(crate) authz: DynamicMessage,
}

/// The kind the read checks, when the mark names one.
pub(crate) fn checked_kind(mark: &Mark) -> Option<String> {
    sub(&mark.declaration, "subject").map(|binding| string(&binding, "kind"))
}

/// Every rule `mark` breaks on its own.
pub(crate) fn refusals(mark: &Mark) -> Vec<(Rule, String)> {
    let mut out = Vec::new();
    let bound = bindings(mark, &mut out);
    read(mark, &bound, &mut out);
    if enum_number(&mark.authz, "kind") != AUTHZ_KIND_AUTHENTICATED
        || requires(&mark.authz).is_empty()
    {
        out.push((
            Rule::S3,
            "not AUTHZ_KIND_AUTHENTICATED with a non-empty requires".to_owned(),
        ));
    }
    // The check asks for the scopes and the record only; a consumer permission
    // is a further demand of the read that it would skip.
    if !string(&mark.authz, "consumer_permission").is_empty() {
        out.push((Rule::S3, "declares a consumer_permission".to_owned()));
    }
    out
}

/// S1 for the bindings; returns the request fields they name.
fn bindings(mark: &Mark, out: &mut Vec<(Rule, String)>) -> Vec<String> {
    let Some(subject) = sub(&mark.declaration, "subject") else {
        out.push((Rule::S1, "subject is unset".to_owned()));
        return Vec::new();
    };
    let within = sub(&mark.declaration, "within");
    let request = mark.descriptor.input();
    for binding in std::iter::once(&subject).chain(within.as_ref()) {
        let kind = string(binding, "kind");
        if !is_lower_snake_case(&kind) || kind == "any" || kind == "none" {
            out.push((
                Rule::S1,
                format!("kind {kind:?} is not a lower_snake_case subject kind"),
            ));
        }
        let field = string(binding, "field");
        match request
            .get_field_by_name(&field)
            .filter(|f| f.kind() == Kind::String && !f.is_list())
        {
            None => out.push((
                Rule::S1,
                format!("field {field:?} is not a singular string field of the request"),
            )),
            // Setting one member of a oneof clears the others, so the read
            // could answer without the id. `optional` is a synthetic oneof.
            Some(f)
                if f.containing_oneof().is_some()
                    && !f.field_descriptor_proto().proto3_optional() =>
            {
                out.push((Rule::S1, format!("field {field:?} is a member of a oneof")));
            }
            Some(_) => {}
        }
    }
    if let Some(within) = &within {
        for name in ["kind", "field"] {
            if string(&subject, name) == string(within, name) {
                out.push((Rule::S1, format!("within names the same {name} as subject")));
            }
        }
    }
    std::iter::once(&subject)
        .chain(within.as_ref())
        .map(|binding| string(binding, "field"))
        .collect()
}

/// S2: the read answers for one id per bound field and nothing else.
fn read(mark: &Mark, bound: &[String], out: &mut Vec<(Rule, String)>) {
    let method = &mark.descriptor;
    let pool = method.parent_pool();
    let mut refuse = |why: String| out.push((Rule::S2, why));
    if method.is_client_streaming() || method.is_server_streaming() {
        refuse("the RPC is not unary".to_owned());
    }
    if idempotency_level(method) != NO_SIDE_EFFECTS {
        refuse("idempotency_level is not NO_SIDE_EFFECTS".to_owned());
    }
    let errors = pool.get_extension_by_name("bones.v1.errors");
    if !declares_error(method, errors.as_ref(), "NOT_FOUND") {
        refuse("bones.v1.errors does not list NOT_FOUND".to_owned());
    }
    if pool
        .get_extension_by_name("bones.v1.batch_of")
        .is_some_and(|batch| method.options().has_extension(&batch))
    {
        refuse("the RPC is a batch".to_owned());
    }
    // An empty page is a success, which says nothing about the subject.
    if method
        .input()
        .fields()
        .chain(method.output().fields())
        .any(|field| matches!(field.kind(), Kind::Message(m) if PAGES.contains(&m.full_name())))
    {
        refuse("the RPC is a list".to_owned());
    }
    for field in method.input().fields() {
        if !bound.iter().any(|name| name == field.name()) && !omissible(&field) {
            refuse(format!(
                "request field {:?} is bound by no mark and is not optional",
                field.name()
            ));
        }
    }
}

/// Whether a request may leave `field` unset: declared `optional` and not
/// REQUIRED.
fn omissible(field: &FieldDescriptor) -> bool {
    let required = field
        .parent_pool()
        .get_extension_by_name("google.api.field_behavior")
        .is_some_and(|behavior| {
            field
                .options()
                .get_extension(&behavior)
                .as_list()
                .is_some_and(|list| list.iter().any(|v| v.as_enum_number() == Some(REQUIRED)))
        });
    field.field_descriptor_proto().proto3_optional() && !required
}

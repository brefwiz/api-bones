// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/delegation_templates.feature`.
//!
//! Every scenario compiles one provider contract against the shipped
//! `bones/v1` files, reads it back through descriptor reflection and runs the
//! check `api-bones-protos` ships over the resulting pool.

use cucumber::{given, then, when};
use prost_reflect::{DescriptorPool, DynamicMessage, Kind, ReflectMessage, Value};

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::DelegationTemplatesWorld;

const TEMPLATES: &str = "bones.v1.delegation_templates";
const ATTRIBUTES: &str = "bones.v1.attributes";
const APPROVALS: &str = "bones.v1.approval_capabilities";
const DEFAULT_ROLES: &str = "bones.v1.default_roles";
const SERVICE: &str = "contract.v1.ProviderService";
const EVENTS_SERVICE: &str = "contract.v1.EventsService";

/// The Unicode format characters a refusal must not carry raw, as inclusive
/// ranges: the ones a scenario can write into a name or value.
const FORMAT_RANGES: [(char, char); 6] = [
    ('\u{ad}', '\u{ad}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{202a}', '\u{202e}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206f}'),
    ('\u{feff}', '\u{feff}'),
];

impl DelegationTemplatesWorld {
    /// The default role `name` the provider service asks for.
    fn default_role(&self, name: &str) -> DynamicMessage {
        declared_messages(self.pool.as_ref(), DEFAULT_ROLES)
            .into_iter()
            .find(|role| text(role, "name") == name)
            .unwrap_or_else(|| panic!("no default role {name}"))
    }

    fn source(&self) -> String {
        let singular = self
            .singular_capability
            .iter()
            .map(|capability| format!("  option (bones.v1.capability) = \"{capability}\";"));
        let audience = self
            .audience
            .iter()
            .map(|audience| format!("  option (bones.v1.capability_audience) = {audience};"));
        let capabilities = self.capabilities.iter().map(|capability| {
            format!("  option (bones.v1.provided_capabilities) = \"{capability}\";")
        });
        let required = self.required_capabilities.iter().map(|capability| {
            format!(
                "  option (bones.v1.required_capabilities) = {{ name: {} }};",
                quoted(capability)
            )
        });
        let broker_scopes = self.broker_scopes.iter().map(|(capability, scope)| {
            format!(
                "  option (bones.v1.provided_broker_scopes) = {{ capability: \"{capability}\" scope: \"{scope}\" }};"
            )
        });
        let groups = self.groups.iter().map(|(group, scope)| {
            let scopes: String = scope
                .iter()
                .map(|scope| format!(" scopes: \"{scope}\""))
                .collect();
            format!(
                "  option (bones.v1.capability_scopes) = {{ capability: \"{group}\"{scopes} }};"
            )
        });
        let approvals = self.approvals.iter().map(|(capability, label)| {
            format!(
                "  option (bones.v1.approval_capabilities) = {{ capability: {} label: {{ text: {} }} }};",
                quoted(capability),
                quoted(label)
            )
        });
        let namespaces = self.invitation_namespaces.iter().map(|namespace| {
            format!(
                "  option (bones.v1.invitation_reference_namespaces) = {};",
                quoted(namespace)
            )
        });
        let relay_only = self.relay_only.iter().map(|capability| {
            format!(
                "  option (bones.v1.relay_only_capabilities) = {};",
                quoted(capability)
            )
        });
        let default_roles = self.default_roles.iter().map(|(name, label, groups)| {
            let groups: Vec<String> = groups.split(',').map(quoted).collect();
            let translations: String = self
                .default_role_translations
                .iter()
                .filter(|(role, _, _)| role == name)
                .map(|(_, language, translated)| {
                    format!(
                        " translations: {{ key: {} value: {} }}",
                        quoted(language),
                        quoted(translated)
                    )
                })
                .collect();
            let listed = |field: &str, entries: &[(String, String)]| -> String {
                entries
                    .iter()
                    .filter(|(role, _)| role == name)
                    .map(|(_, values)| {
                        let values: Vec<String> = values.split(',').map(quoted).collect();
                        format!(" {field}: [{}]", values.join(", "))
                    })
                    .collect()
            };
            let includes = listed("includes", &self.default_role_includes);
            let consumed = listed("consumed_groups", &self.default_role_consumed_groups);
            let audience: String = self
                .default_role_audiences
                .iter()
                .filter(|(role, _)| role == name)
                .map(|(_, audience)| format!(" audience: {audience}"))
                .collect();
            format!(
                "  option (bones.v1.default_roles) = {{ name: {} label: {{ text: {}{translations} }} groups: [{}]{includes}{consumed}{audience} }};",
                quoted(name),
                quoted(label),
                groups.join(", ")
            )
        });
        let dimensions = self
            .dimensions
            .iter()
            .map(|dimension| format!("  option (bones.v1.attributes) = {{ {dimension} }};"));
        let options: Vec<String> = singular
            .chain(audience)
            .chain(capabilities)
            .chain(required)
            .chain(broker_scopes)
            .chain(groups)
            .chain(approvals)
            .chain(namespaces)
            .chain(default_roles)
            .chain(relay_only)
            .chain(dimensions)
            .chain(template_options(&self.templates))
            .collect();
        let second = if self.second_rpc_scopes.is_empty() && self.second_templates.is_empty() {
            String::new()
        } else {
            service_source(
                "OtherService",
                &template_options(&self.second_templates).collect::<Vec<_>>(),
                &rpcs_source(&self.second_rpc_scopes, &[]),
            )
        };
        let events = if self.events_scopes.is_empty() {
            String::new()
        } else {
            let options: Vec<String> = self
                .events_scopes
                .iter()
                .flat_map(|(capability, scope, implied_by)| {
                    let implied = implied_by
                        .iter()
                        .map(|capability| format!(" implied_by: \"{capability}\""))
                        .collect::<String>();
                    [
                        format!("  option (bones.v1.provided_capabilities) = \"{capability}\";"),
                        format!(
                            "  option (bones.v1.provided_broker_scopes) = {{ capability: \"{capability}\" scope: \"{scope}\"{implied} }};"
                        ),
                    ]
                })
                .chain(template_options(&self.events_templates))
                .collect();
            service_source("EventsService", &options, &[])
        };
        let templates_import = if self.without_templates_import {
            ""
        } else {
            "import \"bones/v1/delegation.proto\";\n"
        };
        format!(
            "syntax = \"proto3\";\npackage contract.v1;\n\
             import \"bones/v1/annotations.proto\";\n\
             {templates_import}\
             message Req {{}}\nmessage Res {{}}\n{}{second}{events}",
            service_source(
                "ProviderService",
                &options,
                &rpcs_source(&self.rpc_scopes, &self.public_scopes)
            ),
        )
    }
}

/// Whether a refusal must not carry `c` raw: a control or format character.
fn is_raw(c: char) -> bool {
    c.is_control()
        || FORMAT_RANGES
            .iter()
            .any(|&(first, last)| (first..=last).contains(&c))
}

/// The templates the service declares, as read back from its options.
fn declared_templates(pool: Option<&DescriptorPool>) -> Vec<DynamicMessage> {
    let pool = pool.expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name(TEMPLATES)
        .unwrap_or_else(|| panic!("{TEMPLATES} is not declared"));
    let read = |name: &str| -> Vec<DynamicMessage> {
        let options = pool
            .get_service_by_name(name)
            .expect("the service is declared")
            .options();
        let value = options.get_extension(&extension);
        value
            .as_list()
            .expect("a repeated option")
            .iter()
            .map(|template| template.as_message().expect("a message").clone())
            .collect()
    };
    let templates = read(SERVICE);
    if templates.is_empty() && pool.get_service_by_name(EVENTS_SERVICE).is_some() {
        read(EVENTS_SERVICE)
    } else {
        templates
    }
}

fn declared_grant(pool: Option<&DescriptorPool>, index: usize) -> DynamicMessage {
    let templates = declared_templates(pool);
    let grants = field(templates.last().expect("a template"), "grants");
    grants
        .as_list()
        .expect("a repeated field")
        .get(index)
        .unwrap_or_else(|| panic!("the template has no grant {index}"))
        .as_message()
        .expect("a message")
        .clone()
}

/// The entries of the repeated message option `option` on the provider service.
fn declared_messages(pool: Option<&DescriptorPool>, option: &str) -> Vec<DynamicMessage> {
    let pool = pool.expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name(option)
        .unwrap_or_else(|| panic!("{option} is not declared"));
    let options = pool
        .get_service_by_name(SERVICE)
        .expect("the service is declared")
        .options();
    let value = options.get_extension(&extension);
    value
        .as_list()
        .expect("a repeated option")
        .iter()
        .map(|entry| entry.as_message().expect("a message").clone())
        .collect()
}

/// The approval capabilities the provider service declares, as read back from
/// its options.
fn declared_approvals(pool: Option<&DescriptorPool>) -> Vec<DynamicMessage> {
    declared_messages(pool, APPROVALS)
}

/// The label text of the template `name`.
fn template_label(pool: Option<&DescriptorPool>, name: &str) -> String {
    let templates = declared_templates(pool);
    let template = templates
        .iter()
        .find(|template| text(template, "name") == name)
        .unwrap_or_else(|| panic!("the service ships no template {name}"));
    let label = field(template, "label");
    text(label.as_message().expect("a label"), "text")
}

/// The dimension `name` the provider service declares, as read back from its
/// options.
fn declared_dimension(pool: Option<&DescriptorPool>, name: &str) -> DynamicMessage {
    let pool = pool.expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name(ATTRIBUTES)
        .unwrap_or_else(|| panic!("{ATTRIBUTES} is not declared"));
    let options = pool
        .get_service_by_name(SERVICE)
        .expect("the service is declared")
        .options();
    let value = options.get_extension(&extension);
    value
        .as_list()
        .expect("a repeated option")
        .iter()
        .filter_map(Value::as_message)
        .find(|dimension| text(dimension, "name") == name)
        .unwrap_or_else(|| panic!("the service declares no dimension {name}"))
        .clone()
}

/// The values of the selector on `dimension` in grant `index`, comma-joined.
fn selector_values(pool: Option<&DescriptorPool>, index: usize, dimension: &str) -> String {
    let grant = declared_grant(pool, index);
    let selectors = field(&grant, "selectors");
    let selector = selectors
        .as_list()
        .expect("a repeated field")
        .iter()
        .filter_map(Value::as_message)
        .find(|selector| text(selector, "dimension") == dimension)
        .unwrap_or_else(|| panic!("the grant has no selector on {dimension}"));
    let values: Vec<String> = field(selector, "values")
        .as_list()
        .expect("a repeated field")
        .iter()
        .map(|value| value.as_str().expect("a string").to_owned())
        .collect();
    values.join(", ")
}

/// The name of the approval mode of grant `index`.
fn approval_mode(pool: Option<&DescriptorPool>, index: usize) -> String {
    let grant = declared_grant(pool, index);
    let Kind::Enum(approval) = grant
        .descriptor()
        .get_field_by_name("approval_mode")
        .expect("approval_mode")
        .kind()
    else {
        panic!("approval_mode is not an enum");
    };
    let number = field(&grant, "approval_mode")
        .as_enum_number()
        .expect("an enum value");
    approval
        .get_value(number)
        .expect("a declared value")
        .name()
        .to_owned()
}

/// The budget count and window of grant `index`.
fn budget_of(pool: Option<&DescriptorPool>, index: usize) -> (Option<u32>, Option<u32>) {
    let grant = declared_grant(pool, index);
    let budget = field(&grant, "budget");
    let budget = budget.as_message().expect("a budget");
    (
        field(budget, "count").as_u32(),
        field(budget, "window_seconds").as_u32(),
    )
}

/// The field names of `message`, comma-joined.
fn grammar_fields(pool: Option<&DescriptorPool>, message: &str) -> String {
    let message = pool
        .expect("the provider contract was not compiled")
        .get_message_by_name(message)
        .unwrap_or_else(|| panic!("{message} is not declared"));
    let fields: Vec<String> = message.fields().map(|f| f.name().to_owned()).collect();
    fields.join(", ")
}

/// The number and the containing message of the extension `name`.
fn declared_option(pool: Option<&DescriptorPool>, name: &str) -> (u32, String) {
    let extension = pool
        .expect("the provider contract was not compiled")
        .get_extension_by_name(name)
        .unwrap_or_else(|| panic!("{name} is not declared"));
    (
        extension.number(),
        extension.containing_message().full_name().to_owned(),
    )
}

fn field(message: &DynamicMessage, name: &str) -> Value {
    message
        .get_field_by_name(name)
        .unwrap_or_else(|| panic!("{} has no field {name}", message.descriptor().full_name()))
        .into_owned()
}

fn text(message: &DynamicMessage, name: &str) -> String {
    field(message, name)
        .as_str()
        .unwrap_or_else(|| panic!("{name} is not a string"))
        .to_owned()
}

/// The repeated string field `name`, comma-separated.
fn joined(message: &DynamicMessage, name: &str) -> String {
    field(message, name)
        .as_list()
        .expect("a repeated field")
        .iter()
        .map(|entry| entry.as_str().expect("a string"))
        .collect::<Vec<_>>()
        .join(",")
}

fn quoted(value: &str) -> String {
    format!("\"{value}\"")
}

/// One authenticated RPC per scope in `scopes` and one public RPC per scope in
/// `public`.
fn rpcs_source(scopes: &[String], public: &[String]) -> Vec<String> {
    let authenticated = scopes.iter().enumerate().map(|(index, scope)| {
        format!(
            "  rpc Op{index}(Req) returns (Res) {{\n    \
             option (bones.v1.authz) = {{ kind: AUTHZ_KIND_AUTHENTICATED requires: \"{scope}\" }};\n  }}"
        )
    });
    let open = public.iter().enumerate().map(|(index, scope)| {
        format!(
            "  rpc Public{index}(Req) returns (Res) {{\n    \
             option (bones.v1.authz) = {{ kind: AUTHZ_KIND_PUBLIC reason: \"open\" requires: \"{scope}\" }};\n  }}"
        )
    });
    authenticated.chain(open).collect()
}

fn service_source(name: &str, options: &[String], rpcs: &[String]) -> String {
    format!(
        "service {name} {{\n{}\n{}\n}}\n",
        options.join("\n"),
        rpcs.join("\n")
    )
}

fn template_options(templates: &[String]) -> impl Iterator<Item = String> + '_ {
    templates
        .iter()
        .map(|template| format!("  option (bones.v1.delegation_templates) = {{ {template} }};"))
}

/// One template literal; its name, label and grants may carry the names a table
/// cell stands in for a character.
fn template_source(name: &str, label: &str, grants: &[&str]) -> String {
    let grants: String = grants
        .iter()
        .map(|grant| format!(" grants: {{ {} }}", decode_named_characters(grant)))
        .collect();
    format!(
        "name: {} label: {{ text: {} }}{grants}",
        quoted(&decode_named_characters(name)),
        quoted(&decode_named_characters(label))
    )
}

/// The text with the names a table cell stands in for a character replaced by
/// that character's escape in a quoted text-format string.
fn decode_named_characters(grant: &str) -> String {
    grant
        .replace("<newline>", "\\n")
        .replace("<quote>", "\\\"")
        .replace("<soft-hyphen>", "\\302\\255")
        .replace("<escape>", "\\033")
        .replace("<bidi-override>", "\\342\\200\\256")
        .replace("<space>", " ")
        .replace("<empty>", "")
}

#[given(expr = "a provider with an RPC requiring the scope {string}")]
fn given_rpc_scope(world: &mut DelegationTemplatesWorld, scope: String) {
    world.rpc_scopes.push(scope);
}

#[given(expr = "a provider with a public RPC listing the scope {string}")]
fn given_public_rpc_scope(world: &mut DelegationTemplatesWorld, scope: String) {
    world.public_scopes.push(scope);
}

#[given(expr = "the provider provides the capability {string}")]
fn given_capability(world: &mut DelegationTemplatesWorld, capability: String) {
    world.capabilities.push(capability);
}

#[given(expr = "the provider requires the capability {string}")]
fn given_required_capability(world: &mut DelegationTemplatesWorld, capability: String) {
    world.required_capabilities.push(capability);
}

#[given(expr = "the provider declares the group {string} conferring the scope {string}")]
fn given_group(world: &mut DelegationTemplatesWorld, group: String, scope: String) {
    world.groups.push((group, vec![scope]));
}

#[given(expr = "the provider declares the group {string} conferring the scopes {string}")]
fn given_group_scopes(world: &mut DelegationTemplatesWorld, group: String, scopes: String) {
    let listed = scopes.split(',').map(|scope| scope.trim().to_owned());
    world.groups.push((group, listed.collect()));
}

#[given(
    expr = "the provider declares the dimension {string} matched by segment prefix on {string}"
)]
fn given_prefix_dimension(world: &mut DelegationTemplatesWorld, name: String, separator: String) {
    world.dimensions.push(format!(
        "name: {} type: ATTRIBUTE_TYPE_STRING polarity: ATTRIBUTE_POLARITY_NARROWABLE \
         matching: ATTRIBUTE_MATCHING_SEGMENT_PREFIX separator: {}",
        quoted(&name),
        quoted(&separator)
    ));
}

#[given(expr = "the provider declares the dimension {string} matched exactly")]
fn given_exact_dimension(world: &mut DelegationTemplatesWorld, name: String) {
    world.dimensions.push(format!(
        "name: {} type: ATTRIBUTE_TYPE_STRING polarity: ATTRIBUTE_POLARITY_NARROWABLE \
         matching: ATTRIBUTE_MATCHING_EXACT",
        quoted(&name)
    ));
}

#[given(expr = "the provider declares the dimension {string} matched exactly over UUIDs")]
fn given_uuid_dimension(world: &mut DelegationTemplatesWorld, name: String) {
    world.dimensions.push(format!(
        "name: {} type: ATTRIBUTE_TYPE_UUID polarity: ATTRIBUTE_POLARITY_NARROWABLE \
         matching: ATTRIBUTE_MATCHING_EXACT",
        quoted(&name)
    ));
}

#[given(
    expr = "the provider declares the dimension {string} matched exactly and labelled {string}"
)]
fn given_labelled_dimension(world: &mut DelegationTemplatesWorld, name: String, label: String) {
    world.dimensions.push(format!(
        "name: {} type: ATTRIBUTE_TYPE_STRING polarity: ATTRIBUTE_POLARITY_NARROWABLE \
         matching: ATTRIBUTE_MATCHING_EXACT label: {{ text: {} }}",
        quoted(&name),
        quoted(&label)
    ));
}

#[given(
    expr = "the provider ships the template {string} labelled {string} with the grant {string}"
)]
fn given_template(
    world: &mut DelegationTemplatesWorld,
    name: String,
    label: String,
    grant: String,
) {
    world
        .templates
        .push(template_source(&name, &label, &[grant.as_str()]));
}

#[given(expr = "the provider ships the template {string} labelled {string} with no grant")]
fn given_template_without_grant(world: &mut DelegationTemplatesWorld, name: String, label: String) {
    world.templates.push(template_source(&name, &label, &[]));
}

#[given(
    expr = "the provider ships the template {string} labelled {string} with the grants {string} and {string}"
)]
fn given_template_with_two_grants(
    world: &mut DelegationTemplatesWorld,
    name: String,
    label: String,
    first: String,
    second: String,
) {
    world.templates.push(template_source(
        &name,
        &label,
        &[first.as_str(), second.as_str()],
    ));
}

#[given("the provider contract imports no delegation templates")]
fn given_no_templates_import(world: &mut DelegationTemplatesWorld) {
    world.without_templates_import = true;
}

#[given(expr = "the provider provides the capability {string} through the singular option")]
fn given_singular_capability(world: &mut DelegationTemplatesWorld, capability: String) {
    world.singular_capability = Some(capability);
}

#[given(expr = "the provider declares the capability audience {word}")]
fn given_audience(world: &mut DelegationTemplatesWorld, audience: String) {
    world.audience = Some(audience);
}

#[given(expr = "the provider provides the broker scope {string} of the capability {string}")]
fn given_broker_scope(world: &mut DelegationTemplatesWorld, scope: String, capability: String) {
    world.broker_scopes.push((capability, scope));
}

#[given(
    expr = "a separate events service provides the capability {string} with the broker scope {string} implied by the capability {string}"
)]
fn given_implied_broker_scope(
    world: &mut DelegationTemplatesWorld,
    capability: String,
    scope: String,
    implied_by: String,
) {
    world
        .events_scopes
        .push((capability, scope, Some(implied_by)));
}

#[given(expr = "the provider declares the group {string} conferring no scope")]
fn given_scopeless_group(world: &mut DelegationTemplatesWorld, group: String) {
    world.groups.push((group, Vec::new()));
}

#[given(expr = "a second service with an RPC requiring the scope {string}")]
fn given_second_service_scope(world: &mut DelegationTemplatesWorld, scope: String) {
    world.second_rpc_scopes.push(scope);
}

#[given(
    expr = "the second service ships the template {string} labelled {string} with the grant {string}"
)]
fn given_second_service_template(
    world: &mut DelegationTemplatesWorld,
    name: String,
    label: String,
    grant: String,
) {
    world
        .second_templates
        .push(template_source(&name, &label, &[grant.as_str()]));
}

#[given(
    expr = "the events service ships the template {string} labelled {string} with the grant {string}"
)]
fn given_events_service_template(
    world: &mut DelegationTemplatesWorld,
    name: String,
    label: String,
    grant: String,
) {
    world
        .events_templates
        .push(template_source(&name, &label, &[grant.as_str()]));
}

#[given(
    expr = "the provider flags the capability {string} as an approval capability labelled {string}"
)]
fn given_approval_capability(
    world: &mut DelegationTemplatesWorld,
    capability: String,
    label: String,
) {
    world.approvals.push((capability, label));
}

#[given(expr = "the provider marks the capability {string} as relay-only")]
fn given_relay_only_capability(world: &mut DelegationTemplatesWorld, capability: String) {
    world.relay_only.push(capability);
}

#[given(expr = "the provider answers for the invitation reference namespace {string}")]
fn given_invitation_namespace(world: &mut DelegationTemplatesWorld, namespace: String) {
    world.invitation_namespaces.push(namespace);
}

#[given(
    expr = "the provider asks for the default role {string} labelled {string} over the groups {string}"
)]
fn given_default_role(
    world: &mut DelegationTemplatesWorld,
    name: String,
    label: String,
    groups: String,
) {
    world.default_roles.push((name, label, groups));
}

#[given(expr = "the provider translates the default role {string} into {string} as {string}")]
fn given_default_role_translation(
    world: &mut DelegationTemplatesWorld,
    name: String,
    language: String,
    translated: String,
) {
    world
        .default_role_translations
        .push((name, language, translated));
}

#[given(expr = "the default role {string} includes the roles {string}")]
fn given_default_role_includes(world: &mut DelegationTemplatesWorld, name: String, roles: String) {
    world.default_role_includes.push((name, roles));
}

#[given(expr = "the default role {string} holds the consumed groups {string}")]
fn given_default_role_consumed_groups(
    world: &mut DelegationTemplatesWorld,
    name: String,
    groups: String,
) {
    world.default_role_consumed_groups.push((name, groups));
}

#[given(expr = "the default role {string} declares the audience {word}")]
fn given_default_role_audience(
    world: &mut DelegationTemplatesWorld,
    name: String,
    audience: String,
) {
    world.default_role_audiences.push((name, audience));
}

#[then(expr = "the default role {string} reads back the audience {word} with the number {int}")]
fn then_default_role_audience(
    world: &mut DelegationTemplatesWorld,
    name: String,
    audience: String,
    number: i32,
) {
    let role = world.default_role(&name);
    let read = field(&role, "audience")
        .as_enum_number()
        .expect("an enum field");
    assert_eq!(read, number);
    let Some(Kind::Enum(descriptor)) = role
        .descriptor()
        .get_field_by_name("audience")
        .map(|declared| declared.kind())
    else {
        panic!("audience is not an enum field");
    };
    assert_eq!(
        descriptor
            .get_value(read)
            .expect("a declared audience value")
            .name(),
        audience
    );
}

#[then(expr = "the default role {string} reads back including {string} and consuming {string}")]
fn then_default_role_holdings(
    world: &mut DelegationTemplatesWorld,
    name: String,
    includes: String,
    consumed: String,
) {
    let role = world.default_role(&name);
    let read_includes = joined(&role, "includes");
    let read_consumed = joined(&role, "consumed_groups");
    assert_eq!(read_includes, includes);
    assert_eq!(read_consumed, consumed);
}

#[then(expr = "the default role {string} reads back in {string} as {string}")]
fn then_default_role_translation(
    world: &mut DelegationTemplatesWorld,
    name: String,
    language: String,
    expected: String,
) {
    let role = world.default_role(&name);
    let label = field(&role, "label");
    let translations = field(label.as_message().expect("a label"), "translations");
    let read = translations
        .as_map()
        .expect("a translation map")
        .iter()
        .find(|(key, _)| key.as_str() == Some(language.as_str()))
        .and_then(|(_, translated)| translated.as_str());
    assert_eq!(read, Some(expected.as_str()));
}

#[then(expr = "the default roles read back exactly {string}")]
fn then_default_roles(world: &mut DelegationTemplatesWorld, expected: String) {
    let read: Vec<String> = declared_messages(world.pool.as_ref(), DEFAULT_ROLES)
        .iter()
        .map(|role| {
            let label = field(role, "label");
            let groups = field(role, "groups");
            let groups: Vec<&str> = groups
                .as_list()
                .expect("repeated groups")
                .iter()
                .map(|group| group.as_str().expect("a string"))
                .collect();
            format!(
                "{}={}:{}",
                text(role, "name"),
                text(label.as_message().expect("a label"), "text"),
                groups.join("+")
            )
        })
        .collect();
    assert_eq!(read.join(", "), expected);
}

#[when("the provider contract is validated")]
fn when_validated(world: &mut DelegationTemplatesWorld) {
    let mut compiler = compiler(world.source(), api_bones_protos::files());
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let pool = compiler.descriptor_pool();
    world.outcome = Some(api_bones_protos::delegation_templates::check_delegation_templates(&pool));
    world.pool = Some(pool);
}

#[then(expr = "the service declares {int} delegation template(s)")]
fn then_count(world: &mut DelegationTemplatesWorld, expected: usize) {
    assert_eq!(declared_templates(world.pool.as_ref()).len(), expected);
}

#[then(expr = "the template {string} reads back labelled {string}")]
fn then_template_label(world: &mut DelegationTemplatesWorld, name: String, label: String) {
    assert_eq!(template_label(world.pool.as_ref(), &name), label);
}

#[then(expr = "the dimension {string} reads back labelled {string}")]
fn then_dimension_label(world: &mut DelegationTemplatesWorld, name: String, label: String) {
    let dimension = declared_dimension(world.pool.as_ref(), &name);
    let read = field(&dimension, "label");
    assert_eq!(text(read.as_message().expect("a label"), "text"), label);
}

#[then(expr = "the dimension {string} reads back with no label")]
fn then_dimension_unlabelled(world: &mut DelegationTemplatesWorld, name: String) {
    let dimension = declared_dimension(world.pool.as_ref(), &name);
    assert!(!dimension.has_field_by_name("label"));
}

#[then(expr = "the service declares {int} approval capability/capabilities")]
fn then_approval_count(world: &mut DelegationTemplatesWorld, expected: usize) {
    assert_eq!(declared_approvals(world.pool.as_ref()).len(), expected);
}

#[then(expr = "the approval capability {string} reads back labelled {string}")]
fn then_approval_label(world: &mut DelegationTemplatesWorld, capability: String, label: String) {
    let approvals = declared_approvals(world.pool.as_ref());
    let entry = approvals
        .iter()
        .find(|entry| text(entry, "capability") == capability)
        .unwrap_or_else(|| panic!("{capability} is not flagged as an approval capability"));
    let read = field(entry, "label");
    assert_eq!(text(read.as_message().expect("a label"), "text"), label);
}

#[then(expr = "the invitation reference namespaces read back exactly {string}")]
fn then_invitation_namespaces(world: &mut DelegationTemplatesWorld, expected: String) {
    let pool = world
        .pool
        .as_ref()
        .expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name("bones.v1.invitation_reference_namespaces")
        .expect("the extension is declared");
    let options = pool
        .get_service_by_name(SERVICE)
        .expect("the service is declared")
        .options();
    let value = options.get_extension(&extension);
    let read: Vec<String> = value
        .as_list()
        .expect("a repeated option")
        .iter()
        .map(|namespace| namespace.as_str().expect("a string").to_owned())
        .collect();
    assert_eq!(read.join(", "), expected);
}

#[then(expr = "the provided capabilities read back exactly {string}")]
fn then_provided_capabilities(world: &mut DelegationTemplatesWorld, expected: String) {
    let provided = service_strings(world, "bones.v1.provided_capabilities");
    assert_eq!(provided.join(", "), expected);
}

#[then(expr = "the relay-only capabilities read back exactly {string}")]
fn then_relay_only_capabilities(world: &mut DelegationTemplatesWorld, expected: String) {
    let relay_only = service_strings(world, "bones.v1.relay_only_capabilities");
    assert_eq!(relay_only.join(", "), expected);
}

/// The values of the repeated string service option `name`.
fn service_strings(world: &DelegationTemplatesWorld, name: &str) -> Vec<String> {
    let pool = world
        .pool
        .as_ref()
        .expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name(name)
        .expect("the extension is declared");
    let options = pool
        .get_service_by_name(SERVICE)
        .expect("the service is declared")
        .options();
    let value = options.get_extension(&extension);
    value
        .as_list()
        .expect("a repeated option")
        .iter()
        .map(|capability| capability.as_str().expect("a string").to_owned())
        .collect()
}

#[then(expr = "the capability audience reads back {word} with the number {int}")]
fn then_audience(world: &mut DelegationTemplatesWorld, name: String, number: i32) {
    let pool = world
        .pool
        .as_ref()
        .expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name("bones.v1.capability_audience")
        .expect("the extension is declared");
    let options = pool
        .get_service_by_name(SERVICE)
        .expect("the service is declared")
        .options();
    let value = options.get_extension(&extension);
    let read = value.as_enum_number().expect("an enum option");
    assert_eq!(read, number);
    let Kind::Enum(descriptor) = extension.kind() else {
        panic!("capability_audience is not an enum option");
    };
    assert_eq!(
        descriptor
            .get_value(read)
            .expect("a declared audience value")
            .name(),
        name
    );
}

#[then(expr = "its grant {int} reads back the scope {string}")]
fn then_grant_scope(world: &mut DelegationTemplatesWorld, index: usize, expected: String) {
    assert_eq!(
        text(&declared_grant(world.pool.as_ref(), index), "scope"),
        expected
    );
}

#[then(expr = "the provided broker scope {string} reads back implied by {string}")]
fn then_broker_scope_implied_by(
    world: &mut DelegationTemplatesWorld,
    scope: String,
    expected: String,
) {
    let pool = world
        .pool
        .as_ref()
        .expect("the provider contract was not compiled");
    let extension = pool
        .get_extension_by_name("bones.v1.provided_broker_scopes")
        .expect("the extension is declared");
    let mut entries: Vec<DynamicMessage> = Vec::new();
    for service in pool.services() {
        let options = service.options();
        let value = options.get_extension(&extension);
        entries.extend(
            value
                .as_list()
                .expect("a repeated option")
                .iter()
                .filter_map(Value::as_message)
                .cloned(),
        );
    }
    let entry = entries
        .iter()
        .find(|entry| text(entry, "scope") == scope)
        .unwrap_or_else(|| panic!("no service provides the broker scope {scope}"));
    assert_eq!(text(entry, "implied_by"), expected);
}

#[then(expr = "its grant {int} reads back the group {string}")]
fn then_grant_group(world: &mut DelegationTemplatesWorld, index: usize, expected: String) {
    assert_eq!(
        text(&declared_grant(world.pool.as_ref(), index), "group"),
        expected
    );
}

#[then(expr = "its grant {int} reads back the selector {string} with the values {string}")]
fn then_grant_selector(
    world: &mut DelegationTemplatesWorld,
    index: usize,
    dimension: String,
    expected: String,
) {
    assert_eq!(
        selector_values(world.pool.as_ref(), index, &dimension),
        expected
    );
}

#[then(expr = "its grant {int} reads back the approval mode {string}")]
fn then_grant_approval(world: &mut DelegationTemplatesWorld, index: usize, expected: String) {
    assert_eq!(approval_mode(world.pool.as_ref(), index), expected);
}

#[then(expr = "its grant {int} reads back the budget {int} per {int} seconds")]
fn then_grant_budget(world: &mut DelegationTemplatesWorld, index: usize, count: u32, window: u32) {
    assert_eq!(
        budget_of(world.pool.as_ref(), index),
        (Some(count), Some(window))
    );
}

#[then("the delegation templates are accepted")]
fn then_accepted(world: &mut DelegationTemplatesWorld) {
    let refusals = world
        .outcome
        .as_ref()
        .expect("the provider contract was not validated")
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert_eq!(refusals, "", "the provider's templates were refused");
}

#[then(expr = "the delegation templates are refused with {string}")]
fn then_refused(world: &mut DelegationTemplatesWorld, expected: String) {
    let refusal = world
        .outcome
        .as_ref()
        .expect("the provider contract was not validated")
        .as_ref()
        .expect_err("the provider's templates were accepted");
    assert!(
        refusal.to_string().contains(&expected),
        "refusals `{refusal}` do not name `{expected}`"
    );
}

#[then(expr = "the delegation templates are refused {int} time(s)")]
fn then_refusal_count(world: &mut DelegationTemplatesWorld, expected: usize) {
    let refusal = world
        .outcome
        .as_ref()
        .expect("the provider contract was not validated")
        .as_ref()
        .expect_err("the provider's templates were accepted");
    assert_eq!(refusal.refusals.len(), expected);
}

#[then(expr = "the refusal {string} is reported before {string}")]
fn then_refusal_order(world: &mut DelegationTemplatesWorld, earlier: String, later: String) {
    let refusal = world
        .outcome
        .as_ref()
        .expect("the provider contract was not validated")
        .as_ref()
        .expect_err("the provider's templates were accepted");
    let reasons = refusal.to_string();
    assert!(
        reasons.find(&earlier).is_some(),
        "refusals `{reasons}` do not name `{earlier}`"
    );
    assert!(
        reasons.find(&later).is_some(),
        "refusals `{reasons}` do not name `{later}`"
    );
    assert!(
        reasons.find(&earlier) < reasons.find(&later),
        "refusals `{reasons}` do not report `{earlier}` before `{later}`"
    );
}

#[then("the refusal shows no control or format character")]
fn then_refusal_shows_no_raw_character(world: &mut DelegationTemplatesWorld) {
    let refusal = world
        .outcome
        .as_ref()
        .expect("the provider contract was not validated")
        .as_ref()
        .expect_err("the provider's templates were accepted");
    assert!(
        refusal
            .refusals
            .iter()
            .all(|each| !each.to_string().chars().any(is_raw)),
        "a refusal in `{}` shows a raw control or format character",
        refusal.to_string().escape_debug()
    );
}

#[then(expr = "the grant grammar message {string} declares exactly the fields {string}")]
fn then_grammar_fields(world: &mut DelegationTemplatesWorld, message: String, expected: String) {
    assert_eq!(grammar_fields(world.pool.as_ref(), &message), expected);
}

#[then(expr = "the service option {string} is declared with the number {int}")]
fn then_option_number(world: &mut DelegationTemplatesWorld, name: String, number: u32) {
    assert_eq!(
        declared_option(world.pool.as_ref(), &name),
        (number, "google.protobuf.ServiceOptions".to_owned())
    );
}

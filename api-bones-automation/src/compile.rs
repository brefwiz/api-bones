// SPDX-License-Identifier: MIT
//! The reference compiler: a product's descriptor set to its serialized
//! `AutomationManifest`.

use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

use prost_reflect::{
    DescriptorPool, DynamicMessage, ExtensionDescriptor, FieldDescriptor, Kind, MessageDescriptor,
    MethodDescriptor, ReflectMessage, Value, prost::Message,
};

use crate::batch_of::{NO_SIDE_EFFECTS, authorization, idempotency_level};
use crate::digest::declaration_digest;
use crate::document::{DocumentError, DocumentInput, DocumentPhase};
use crate::manifest::{BASE_FORMAT, HANDLES_FORMAT, MANIFEST_FORMAT, declares_handles};
use crate::method_shape::batch_get_item;
use crate::pool::{shipped, transcode};
use crate::subject_check::{self, Mark};

/// The enum number of `AUTHZ_KIND_AUTHENTICATED`.
pub(crate) const AUTHZ_KIND_AUTHENTICATED: i32 = 4;
/// The enum number of `ACTION_EFFECT_PURE`.
const EFFECT_PURE: i32 = 1;
/// The enum number of `IDEMPOTENCY_MODE_KEYED`.
const IDEMPOTENCY_KEYED: i32 = 2;
/// The enum numbers of `TASK_START_AUTOMATIC` and `TASK_START_OFFERED`.
const TASK_STARTS: [i32; 2] = [1, 2];
/// The enum numbers of `DATA_CLASSIFICATION_PUBLIC` and `_INTERNAL`.
const OPEN_CLASSIFICATIONS: [i32; 2] = [1, 2];
/// The most matches a document holds, and labels or subjects a match holds.
const MAX_MATCH_ITEMS: usize = 20;
/// Untyped payloads: a field of one of these types makes a generic dispatcher.
const UNTYPED: [&str; 3] = [
    "google.protobuf.Any",
    "google.protobuf.Struct",
    "google.protobuf.Value",
];

/// What a release compiles from.
#[derive(Debug, Clone, Copy)]
pub struct CompileInput<'a> {
    /// A serialized `FileDescriptorSet` holding every declaring file and every
    /// file they import, extension options included (`protoc
    /// --include_imports`, or `buf build`).
    pub descriptor_set: &'a [u8],
    /// `(import path, source bytes)` of the files of the product's repository
    /// at `commit`. Files the build resolves from outside the repository are
    /// not passed; files of the set that are not listed here stay out of the
    /// declaration digest.
    pub sources: &'a [(String, Vec<u8>)],
    /// The service segment of the SVID the product's workloads present.
    pub product: &'a str,
    /// The released version, as tagged, without a leading `v`.
    pub version: &'a str,
    /// The full lowercase hex commit SHA the release was built from.
    pub commit: &'a str,
}

/// The rule a refusal applies. `D1`-`D8` are the document rules of the
/// manifest contract; `T1`, `A1`-`A7` and `C1` the declaration rules of
/// `bones/v1/annotations.proto`; `S1`-`S3` the mark rules of
/// `bones/v1/subject_check.proto`; `U1` an unset closed choice; `M1` a template
/// that is not shaped as the contract requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Rule {
    D1,
    D2,
    D3,
    D4,
    D5,
    D6,
    D7,
    D8,
    T1,
    A1,
    A2,
    A3,
    A4,
    A5,
    A6,
    A7,
    C1,
    S1,
    S2,
    S3,
    U1,
    M1,
}

impl Rule {
    /// The rule's name as the contract writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::D1 => "D1",
            Self::D2 => "D2",
            Self::D3 => "D3",
            Self::D4 => "D4",
            Self::D5 => "D5",
            Self::D6 => "D6",
            Self::D7 => "D7",
            Self::D8 => "D8",
            Self::T1 => "T1",
            Self::A1 => "A1",
            Self::A2 => "A2",
            Self::A3 => "A3",
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::A6 => "A6",
            Self::A7 => "A7",
            Self::C1 => "C1",
            Self::S1 => "S1",
            Self::S2 => "S2",
            Self::S3 => "S3",
            Self::U1 => "U1",
            Self::M1 => "M1",
        }
    }
}

/// One declaration or template the compiler refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub rule: Rule,
    /// Where: `trigger <event>`, `action <method>`, `subject check <method>`
    /// or `template <name> ...`.
    pub site: String,
    pub detail: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {}: {}",
            self.rule.as_str(),
            self.site,
            self.detail
        )
    }
}

/// Why nothing was compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// The descriptor set does not decode into a complete pool.
    Descriptors(String),
    /// The set declares no trigger, action or template.
    NoDeclarations,
    /// `product`, `version` or `commit` is not well formed.
    Input(String),
    /// A file that carries a declaration has no entry in `sources`.
    MissingSource(String),
    /// Every refusal found, in a stable order.
    Refused(Vec<Refusal>),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Descriptors(why) => write!(f, "descriptor set is unusable: {why}"),
            Self::NoDeclarations => f.write_str("no trigger, action or template is declared"),
            Self::Input(why) => write!(f, "release input is invalid: {why}"),
            Self::MissingSource(file) => {
                write!(f, "declaring file {file} has no source in the repository")
            }
            Self::Refused(refusals) => write_refusals(f, refusals),
        }
    }
}

/// Implement `Display` and `Error` for a check's error enum shaped
/// `Descriptors(String)` / `Refused(Vec<_>)`, so each check states only its type.
macro_rules! impl_check_error {
    ($error:ty) => {
        impl fmt::Display for $error {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    Self::Descriptors(why) => write!(f, "descriptor set is unusable: {why}"),
                    Self::Refused(refusals) => crate::compile::write_refusals(f, refusals),
                }
            }
        }

        impl std::error::Error for $error {}
    };
}
pub(crate) use impl_check_error;

/// Write `refusals` separated by `"; "`.
pub(crate) fn write_refusals<T: fmt::Display>(
    f: &mut fmt::Formatter<'_>,
    refusals: &[T],
) -> fmt::Result {
    for (i, refusal) in refusals.iter().enumerate() {
        if i > 0 {
            f.write_str("; ")?;
        }
        fmt::Display::fmt(refusal, f)?;
    }
    Ok(())
}

impl std::error::Error for CompileError {}

/// What a product's build checks: its declarations, without its identity.
///
/// The product is the service segment of the SVID its workloads present, so
/// a build has none to give; the release names it in [`CompileInput`].
#[derive(Debug, Clone, Copy)]
pub struct SurfaceInput<'a> {
    /// A serialized `FileDescriptorSet`, as in [`CompileInput::descriptor_set`].
    pub descriptor_set: &'a [u8],
    /// `(import path, source bytes)` of the product's repository files, as in
    /// [`CompileInput::sources`].
    pub sources: &'a [(String, Vec<u8>)],
}

/// A declared surface that [`check_surface`] accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckedSurface {
    /// Full names of the event messages declared as triggers, ordered.
    pub triggers: Vec<String>,
    /// Full names of the methods declared as actions, ordered.
    pub actions: Vec<String>,
    /// Names of the templates the product ships, ordered.
    pub templates: Vec<String>,
    /// Full names of the methods marked as subject checks, ordered.
    pub subject_checks: Vec<String>,
    /// The `declaration_digest` of the manifest the release compiles from the
    /// same input, which the product serves in its `AutomationSurfaceRef`.
    pub declaration_digest: String,
}

/// Check a product's declarations without its identity.
///
/// Applies every rule [`compile`] applies, from the same code, and computes
/// the digest it would put in the manifest. A template references its own
/// product's triggers and actions with `product` empty; a reference naming a
/// product names another one and is left to the layer. Naming the declaring
/// product itself is the one refusal that needs the identity, so only
/// [`compile`] makes it (M1).
///
/// # Errors
///
/// [`CompileError`] listing every rule the declarations break;
/// [`CompileError::NoDeclarations`] when the set declares nothing.
pub fn check_surface(input: &SurfaceInput<'_>) -> Result<CheckedSurface, CompileError> {
    let checked = check(input.descriptor_set, input.sources, None)?;
    let mut templates: Vec<String> = checked
        .templates
        .iter()
        .map(|t| string(t, "name"))
        .collect();
    templates.sort();
    Ok(CheckedSurface {
        triggers: checked.surface.triggers.keys().cloned().collect(),
        actions: checked.surface.actions.keys().cloned().collect(),
        templates,
        subject_checks: checked.surface.marks.keys().cloned().collect(),
        declaration_digest: checked.declaration_digest,
    })
}

/// Compile the manifest of `input` and return its serialized bytes.
///
/// Equal input gives equal bytes: every repeated field is ordered as the
/// contract states, and references to the product itself are resolved.
///
/// # Errors
///
/// [`CompileError`] listing every rule the input breaks.
pub fn compile(input: &CompileInput<'_>) -> Result<Vec<u8>, CompileError> {
    check_release(input)?;
    let Checked {
        surface,
        mut templates,
        schema,
        declaration_digest,
    } = check(input.descriptor_set, input.sources, Some(input.product))?;

    templates.sort_by_cached_key(|t| string(t, "name"));
    let mut manifest = DynamicMessage::new(shipped("bones.v1.AutomationManifest"));
    let format = if !surface.marks.is_empty() {
        MANIFEST_FORMAT
    } else if templates.iter().any(declares_handles) {
        HANDLES_FORMAT
    } else {
        BASE_FORMAT
    };
    manifest.set_field_by_name("format", Value::U32(format));
    manifest.set_field_by_name("product", Value::String(input.product.to_owned()));
    manifest.set_field_by_name("version", Value::String(input.version.to_owned()));
    manifest.set_field_by_name("commit", Value::String(input.commit.to_owned()));
    manifest.set_field_by_name("declaration_digest", Value::String(declaration_digest));
    manifest.set_field_by_name("triggers", messages(surface.manifest_triggers()));
    manifest.set_field_by_name("actions", messages(surface.manifest_actions()));
    manifest.set_field_by_name("templates", messages(templates));
    manifest.set_field_by_name("schema", Value::Message(schema));
    manifest.set_field_by_name(
        "subject_checks",
        messages(surface.manifest_subject_checks()),
    );
    Ok(manifest.encode_to_vec())
}

/// Declarations every rule accepts, with what the manifest is built from.
struct Checked {
    surface: Surface,
    /// Each template as declared, its own references resolved when the
    /// product is known.
    templates: Vec<DynamicMessage>,
    schema: DynamicMessage,
    declaration_digest: String,
}

/// The checks [`compile`] and [`check_surface`] share; `product` is `None`
/// when the identity is not known.
fn check(
    descriptor_set: &[u8],
    sources: &[(String, Vec<u8>)],
    product: Option<&str>,
) -> Result<Checked, CompileError> {
    let pool = DescriptorPool::decode(descriptor_set)
        .map_err(|e| CompileError::Descriptors(e.to_string()))?;
    if pool
        .get_extension_by_name(subject_check::EXTENSION)
        .is_some()
        && pool.get_extension_by_name("bones.v1.authz").is_none()
    {
        return Err(CompileError::Descriptors(
            "a subject check needs bones/v1/annotations.proto for the read's authorization"
                .to_owned(),
        ));
    }
    let Some(ext) = Extensions::find(&pool) else {
        return Err(CompileError::NoDeclarations);
    };
    let surface = Surface::read(&pool, &ext);
    if surface.triggers.is_empty()
        && surface.actions.is_empty()
        && surface.templates.is_empty()
        && surface.marks.is_empty()
    {
        return Err(CompileError::NoDeclarations);
    }
    let own_files: BTreeSet<&str> = sources.iter().map(|(p, _)| p.as_str()).collect();
    let templates = {
        let mut checker = Checker::new(product.unwrap_or_default(), &surface, &ext, own_files);
        checker.declarations();
        checker.subject_checks();
        let templates = checker.templates();
        if !checker.refusals.is_empty() {
            return Err(CompileError::Refused(checker.refusals));
        }
        templates
    };

    for file in &surface.declaring_files {
        if !sources.iter().any(|(path, _)| path == file) {
            return Err(CompileError::MissingSource(file.clone()));
        }
    }
    let (schema, schema_files) = schema(descriptor_set, &pool, &surface.declaring_files);
    let in_repo: Vec<(String, Vec<u8>)> = sources
        .iter()
        .filter(|(path, _)| schema_files.contains(path))
        .cloned()
        .collect();
    Ok(Checked {
        surface,
        templates,
        schema,
        declaration_digest: declaration_digest(&in_repo),
    })
}

fn messages(items: Vec<DynamicMessage>) -> Value {
    Value::List(items.into_iter().map(Value::Message).collect())
}

fn check_release(input: &CompileInput<'_>) -> Result<(), CompileError> {
    let bad = |why: &str| Err(CompileError::Input(why.to_owned()));
    if input.product.is_empty() {
        return bad("product is empty");
    }
    if input.version.is_empty() || input.version.starts_with('v') {
        return bad("version must be non-empty and carry no leading v");
    }
    let hex = input.commit.len() == 40
        && input
            .commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !hex {
        return bad("commit must be a full lowercase hex SHA");
    }
    Ok(())
}

// ---- reading dynamic messages ----

pub(crate) fn string(message: &DynamicMessage, field: &str) -> String {
    message
        .get_field_by_name(field)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(crate) fn sub(message: &DynamicMessage, field: &str) -> Option<DynamicMessage> {
    if !message.has_field_by_name(field) {
        return None;
    }
    message.get_field_by_name(field)?.as_message().cloned()
}

fn subs(message: &DynamicMessage, field: &str) -> Vec<DynamicMessage> {
    message
        .get_field_by_name(field)
        .and_then(|v| {
            v.as_list()
                .map(|l| l.iter().filter_map(|x| x.as_message().cloned()).collect())
        })
        .unwrap_or_default()
}

/// The populated member of `oneof` in `message`: its field name and value.
fn case(message: &DynamicMessage, oneof: &str) -> Option<(String, Value)> {
    message.fields().find_map(|(field, value)| {
        let member = field.containing_oneof()?;
        (member.name() == oneof).then(|| (field.name().to_owned(), value.clone()))
    })
}

pub(crate) fn enum_number(message: &DynamicMessage, field: &str) -> i32 {
    message
        .get_field_by_name(field)
        .and_then(|v| v.as_enum_number())
        .unwrap_or_default()
}

pub(crate) fn strings(message: &DynamicMessage, field: &str) -> Vec<String> {
    message
        .get_field_by_name(field)
        .and_then(|v| {
            v.as_list().map(|l| {
                l.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn has_label(message: &DynamicMessage) -> bool {
    sub(message, "label").is_some_and(|l| !string(&l, "text").is_empty())
}

fn msg_mut<'a>(message: &'a mut DynamicMessage, field: &str) -> Option<&'a mut DynamicMessage> {
    if !message.has_field_by_name(field) {
        return None;
    }
    message.get_field_by_name_mut(field)?.as_message_mut()
}

fn list_mut<'a>(
    message: &'a mut DynamicMessage,
    field: &str,
) -> impl Iterator<Item = &'a mut DynamicMessage> {
    message
        .get_field_by_name_mut(field)
        .and_then(Value::as_list_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_message_mut)
}

// ---- the declared surface ----

/// The automation options a descriptor set defines. An option the set does
/// not define is one the product does not use: `trigger` and `action` live in
/// the annotations file, `templates` only in the manifest file, which a
/// product declaring actions or triggers need not import.
struct Extensions {
    trigger: Option<ExtensionDescriptor>,
    action: Option<ExtensionDescriptor>,
    templates: Option<ExtensionDescriptor>,
    subject_check: Option<ExtensionDescriptor>,
    authz: ExtensionDescriptor,
    classification: ExtensionDescriptor,
}

impl Extensions {
    /// `None` when the set defines none of the automation options.
    fn find(pool: &DescriptorPool) -> Option<Self> {
        let trigger = pool.get_extension_by_name("bones.v1.automation_trigger");
        let action = pool.get_extension_by_name("bones.v1.automation_action");
        let templates = pool.get_extension_by_name("bones.v1.automation_templates");
        let subject_check = pool.get_extension_by_name(subject_check::EXTENSION);
        if trigger.is_none() && action.is_none() && templates.is_none() && subject_check.is_none() {
            return None;
        }
        Some(Self {
            trigger,
            action,
            templates,
            subject_check,
            authz: pool.get_extension_by_name("bones.v1.authz")?,
            classification: pool.get_extension_by_name("bones.v1.classification")?,
        })
    }
}

struct Trigger {
    event: String,
    message: MessageDescriptor,
    declaration: DynamicMessage,
}

struct Action {
    method: String,
    descriptor: MethodDescriptor,
    declaration: DynamicMessage,
    authz: DynamicMessage,
}

impl Action {
    fn flag(&self, name: &str) -> bool {
        self.declaration
            .get_field_by_name(name)
            .and_then(|v| v.as_bool())
            .unwrap_or_default()
    }
}

struct Surface {
    triggers: BTreeMap<String, Trigger>,
    actions: BTreeMap<String, Action>,
    templates: Vec<DynamicMessage>,
    marks: BTreeMap<String, Mark>,
    declaring_files: BTreeSet<String>,
}

impl Surface {
    fn from_manifest(manifest: &DynamicMessage) -> Result<Self, String> {
        let schema = sub(manifest, "schema").ok_or("manifest has no schema")?;
        let pool = DescriptorPool::decode(schema.encode_to_vec().as_slice())
            .map_err(|e| format!("manifest schema does not decode: {e}"))?;
        let mut surface = Self {
            triggers: BTreeMap::new(),
            actions: BTreeMap::new(),
            templates: Vec::new(),
            marks: BTreeMap::new(),
            declaring_files: BTreeSet::new(),
        };
        for trigger in subs(manifest, "triggers") {
            let event = string(&trigger, "event");
            let message = pool
                .get_message_by_name(&event)
                .ok_or_else(|| format!("declared trigger {event:?} is absent from schema"))?;
            let declaration = sub(&trigger, "declaration")
                .ok_or_else(|| format!("trigger {event:?} has no declaration"))?;
            if surface
                .triggers
                .insert(
                    event.clone(),
                    Trigger {
                        event: event.clone(),
                        message,
                        declaration,
                    },
                )
                .is_some()
            {
                return Err(format!("trigger {event:?} is declared twice"));
            }
        }
        for action in subs(manifest, "actions") {
            let method = string(&action, "method");
            let descriptor = pool
                .services()
                .flat_map(|s| s.methods().collect::<Vec<_>>())
                .find(|m| m.full_name() == method)
                .ok_or_else(|| format!("declared action {method:?} is absent from schema"))?;
            let declaration = sub(&action, "declaration")
                .ok_or_else(|| format!("action {method:?} has no declaration"))?;
            let mut authz = DynamicMessage::new(shipped("bones.v1.AuthzRule"));
            authz.set_field_by_name(
                "requires",
                Value::List(
                    strings(&action, "grants")
                        .into_iter()
                        .map(Value::String)
                        .collect(),
                ),
            );
            if surface
                .actions
                .insert(
                    method.clone(),
                    Action {
                        method: method.clone(),
                        descriptor,
                        declaration,
                        authz,
                    },
                )
                .is_some()
            {
                return Err(format!("action {method:?} is declared twice"));
            }
        }
        Ok(surface)
    }

    fn read(pool: &DescriptorPool, ext: &Extensions) -> Self {
        let mut surface = Self {
            triggers: BTreeMap::new(),
            actions: BTreeMap::new(),
            templates: Vec::new(),
            marks: BTreeMap::new(),
            declaring_files: BTreeSet::new(),
        };
        for message in pool.all_messages() {
            let options = message.options();
            let Some(trigger) = &ext.trigger else {
                break;
            };
            if !options.has_extension(trigger) {
                continue;
            }
            let value = options.get_extension(trigger);
            let declaration = value.as_message().expect("a trigger is a message");
            let event = message.full_name().to_owned();
            surface
                .declaring_files
                .insert(message.parent_file().name().to_owned());
            surface.triggers.insert(
                event.clone(),
                Trigger {
                    event,
                    declaration: transcode(declaration, "bones.v1.AutomationTrigger"),
                    message,
                },
            );
        }
        for service in pool.services() {
            surface.read_service(&service, ext);
        }
        surface
    }

    fn read_service(&mut self, service: &prost_reflect::ServiceDescriptor, ext: &Extensions) {
        let options = service.options();
        if let Some(templates) = ext.templates.as_ref().filter(|t| options.has_extension(t)) {
            let found = options.get_extension(templates);
            for template in found.as_list().unwrap_or_default() {
                let template = template.as_message().expect("a template is a message");
                self.declaring_files
                    .insert(service.parent_file().name().to_owned());
                self.templates
                    .push(transcode(template, "bones.v1.AutomationTemplate"));
            }
        }
        for method in service.methods() {
            let options = method.options();
            if let Some(mark) = ext
                .subject_check
                .as_ref()
                .filter(|m| options.has_extension(m))
            {
                self.declaring_files
                    .insert(method.parent_file().name().to_owned());
                let declaration = options.get_extension(mark);
                let authz = options
                    .has_extension(&ext.authz)
                    .then(|| options.get_extension(&ext.authz).as_message().cloned())
                    .flatten();
                self.marks.insert(
                    method.full_name().to_owned(),
                    Mark {
                        declaration: transcode(
                            declaration.as_message().expect("a mark is a message"),
                            "bones.v1.SubjectCheck",
                        ),
                        authz: authz
                            .unwrap_or_else(|| DynamicMessage::new(shipped("bones.v1.AuthzRule"))),
                        descriptor: method.clone(),
                    },
                );
            }
            let Some(action) = &ext.action else {
                continue;
            };
            if !options.has_extension(action) {
                continue;
            }
            let declaration = options.get_extension(action);
            let authz = if options.has_extension(&ext.authz) {
                options.get_extension(&ext.authz).as_message().cloned()
            } else {
                None
            };
            self.declaring_files
                .insert(method.parent_file().name().to_owned());
            self.actions.insert(
                method.full_name().to_owned(),
                Action {
                    method: method.full_name().to_owned(),
                    declaration: transcode(
                        declaration.as_message().expect("an action is a message"),
                        "bones.v1.AutomationAction",
                    ),
                    authz: authz
                        .unwrap_or_else(|| DynamicMessage::new(shipped("bones.v1.AuthzRule"))),
                    descriptor: method,
                },
            );
        }
    }

    fn manifest_triggers(&self) -> Vec<DynamicMessage> {
        self.triggers
            .values()
            .map(|t| {
                let mut m = DynamicMessage::new(shipped("bones.v1.ManifestTrigger"));
                m.set_field_by_name("event", Value::String(t.event.clone()));
                m.set_field_by_name("declaration", Value::Message(t.declaration.clone()));
                m
            })
            .collect()
    }

    fn manifest_subject_checks(&self) -> Vec<DynamicMessage> {
        self.marks
            .iter()
            .map(|(method, mark)| {
                let mut m = DynamicMessage::new(shipped("bones.v1.ManifestSubjectCheck"));
                m.set_field_by_name("method", Value::String(method.clone()));
                m.set_field_by_name("declaration", Value::Message(mark.declaration.clone()));
                m.set_field_by_name(
                    "grants",
                    Value::List(
                        requires(&mark.authz)
                            .into_iter()
                            .map(Value::String)
                            .collect(),
                    ),
                );
                m
            })
            .collect()
    }

    fn manifest_actions(&self) -> Vec<DynamicMessage> {
        self.actions
            .values()
            .map(|a| {
                let mut m = DynamicMessage::new(shipped("bones.v1.ManifestAction"));
                m.set_field_by_name("method", Value::String(a.method.clone()));
                m.set_field_by_name("declaration", Value::Message(a.declaration.clone()));
                m.set_field_by_name(
                    "grants",
                    Value::List(requires(&a.authz).into_iter().map(Value::String).collect()),
                );
                m
            })
            .collect()
    }
}

pub(crate) fn requires(authz: &DynamicMessage) -> Vec<String> {
    strings(authz, "requires")
}

// ---- the schema ----

/// The `FileDescriptorSet` of the declaring files and everything they import,
/// dependencies before dependents and otherwise by name, without source info;
/// and the names of its files.
fn schema(
    set: &[u8],
    pool: &DescriptorPool,
    roots: &BTreeSet<String>,
) -> (DynamicMessage, BTreeSet<String>) {
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut pending: Vec<String> = roots.iter().cloned().collect();
    while let Some(name) = pending.pop() {
        if deps.contains_key(&name) {
            continue;
        }
        let file = pool
            .files()
            .find(|f| f.name() == name)
            .expect("a declaring or imported file is in its own pool");
        let imports: Vec<String> = file.dependencies().map(|d| d.name().to_owned()).collect();
        pending.extend(imports.iter().cloned());
        deps.insert(name, imports);
    }

    let mut ordered: Vec<String> = Vec::new();
    while ordered.len() < deps.len() {
        let next = deps
            .iter()
            .filter(|(name, _)| !ordered.contains(name))
            .find(|(_, imports)| imports.iter().all(|i| ordered.contains(i)))
            .map(|(name, _)| name.clone())
            .expect("an import graph is acyclic");
        ordered.push(next);
    }

    let source = DynamicMessage::decode(shipped("google.protobuf.FileDescriptorSet"), set)
        .expect("a set that built a pool decodes as a set");
    let mut files = subs(&source, "file");
    files.retain(|f| deps.contains_key(&string(f, "name")));
    for file in &mut files {
        file.clear_field_by_name("source_code_info");
    }
    files.sort_by_cached_key(|f| {
        let name = string(f, "name");
        ordered.iter().position(|o| *o == name)
    });
    let mut out = DynamicMessage::new(shipped("google.protobuf.FileDescriptorSet"));
    out.set_field_by_name("file", messages(files));
    (out, deps.into_keys().collect())
}

// ---- the rules ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Text,
    Integer,
    Boolean,
}

/// What a step may read: its document's trigger, parameters and earlier steps.
struct Scope {
    trigger: Option<MessageDescriptor>,
    params: BTreeMap<String, Option<Shape>>,
    /// Earlier step ids and their action's response, when it is the
    /// product's own.
    earlier: BTreeMap<String, Option<MessageDescriptor>>,
    /// Every step id of the document.
    ids: BTreeSet<String>,
}

struct Checker<'a> {
    /// The declaring product; empty when a build checks without its identity.
    product: &'a str,
    surface: &'a Surface,
    ext: &'a Extensions,
    /// Import paths of the product's own files: the classification rule
    /// descends only into messages defined in them.
    own_files: BTreeSet<&'a str>,
    refusals: Vec<Refusal>,
    /// Present only for the layer's document check; compilation defers other
    /// products until their manifests have been admitted.
    admitted: Option<&'a BTreeMap<String, Surface>>,
}

impl<'a> Checker<'a> {
    fn new(
        product: &'a str,
        surface: &'a Surface,
        ext: &'a Extensions,
        own_files: BTreeSet<&'a str>,
    ) -> Self {
        Self {
            product,
            surface,
            ext,
            own_files,
            refusals: Vec::new(),
            admitted: None,
        }
    }

    fn refuse(&mut self, rule: Rule, site: &str, detail: impl Into<String>) {
        self.refusals.push(Refusal {
            rule,
            site: site.to_owned(),
            detail: detail.into(),
        });
    }

    fn declarations(&mut self) {
        let surface = self.surface;
        for trigger in surface.triggers.values() {
            if !has_label(&trigger.declaration) {
                self.refuse(Rule::T1, &format!("trigger {}", trigger.event), "no label");
            }
            self.classified(&format!("trigger {}", trigger.event), &trigger.message);
        }
        for action in surface.actions.values() {
            let site = format!("action {}", action.method);
            let effect = enum_number(&action.declaration, "effect");
            if !has_label(&action.declaration) || effect == 0 {
                self.refuse(Rule::A1, &site, "no label, or the effect is unspecified");
            }
            let kind = enum_number(&action.authz, "kind");
            if kind != AUTHZ_KIND_AUTHENTICATED || requires(&action.authz).is_empty() {
                self.refuse(
                    Rule::A2,
                    &site,
                    "not AUTHZ_KIND_AUTHENTICATED with a non-empty requires",
                );
            }
            if action.descriptor.is_client_streaming() || action.descriptor.is_server_streaming() {
                self.refuse(Rule::A3, &site, "the RPC is not unary");
            }
            self.idempotency(&site, action, effect);
            self.resolves(&site, action, effect);
            let (request, response) = (action.descriptor.input(), action.descriptor.output());
            self.untyped(&site, &request);
            self.untyped(&site, &response);
            if effect == EFFECT_PURE {
                self.classified(&site, &response);
            }
            if action.flag("person_reserved") && action.flag("planner_pinned") {
                self.refuse(
                    Rule::A7,
                    &site,
                    "person_reserved and planner_pinned are both set",
                );
            }
        }
    }

    /// A4: a lasting action declares how a repeat behaves, and a keyed one
    /// names top-level request fields.
    fn idempotency(&mut self, site: &str, action: &Action, effect: i32) {
        let mode = enum_number(&action.declaration, "idempotency");
        if effect != EFFECT_PURE && mode == 0 {
            self.refuse(
                Rule::A4,
                site,
                "the effect is not PURE and idempotency is unspecified",
            );
        }
        if mode == IDEMPOTENCY_KEYED {
            let request = action.descriptor.input();
            let keys = strings(&action.declaration, "idempotency_key_fields");
            if keys.is_empty() {
                self.refuse(Rule::A4, site, "KEYED idempotency names no key field");
            }
            for key in keys {
                if request.get_field_by_name(&key).is_none() {
                    self.refuse(
                        Rule::A4,
                        site,
                        format!("key field {key:?} is not a top-level field of the request"),
                    );
                }
            }
        }
    }

    /// A5: `resolves` belongs to a read action and names real fields.
    fn resolves(&mut self, site: &str, action: &Action, effect: i32) {
        let Some(resolver) = sub(&action.declaration, "resolves") else {
            return;
        };
        if effect != EFFECT_PURE {
            self.refuse(
                Rule::A5,
                site,
                "resolves is set on an action that is not PURE",
            );
        }
        let query = string(&resolver, "query_field");
        if action
            .descriptor
            .input()
            .get_field_by_name(&query)
            .is_none()
        {
            self.refuse(
                Rule::A5,
                site,
                format!("query_field {query:?} is not a top-level field of the request"),
            );
        }
        let results = string(&resolver, "results_field");
        let candidate = match resolve_path(&action.descriptor.output(), &results) {
            Ok(field) => match field.kind() {
                Kind::Message(message) if field.is_list() && !field.is_map() => Some(message),
                _ => None,
            },
            Err(why) => {
                self.refuse(Rule::A5, site, format!("results_field {results:?}: {why}"));
                return;
            }
        };
        let Some(candidate) = candidate else {
            self.refuse(
                Rule::A5,
                site,
                format!("results_field {results:?} is not a repeated message field"),
            );
            return;
        };
        for name in ["value_field", "label_field"] {
            let path = string(&resolver, name);
            if let Err(why) = resolve_path(&candidate, &path) {
                self.refuse(Rule::A5, site, format!("{name} {path:?}: {why}"));
            }
        }
        self.lookup(site, action, &resolver, &candidate);
    }

    /// A5: `lookup_method` finds the resolver's candidates again from the text
    /// a binding holds.
    fn lookup(
        &mut self,
        site: &str,
        action: &Action,
        resolver: &DynamicMessage,
        candidate: &MessageDescriptor,
    ) {
        let lookup = string(resolver, "lookup_method");
        if lookup.is_empty() {
            return;
        }
        if let Err(why) = self.looks_up(action, &lookup, candidate) {
            self.refuse(Rule::A5, site, format!("lookup_method {lookup:?}: {why}"));
        }
        let value = string(resolver, "value_field");
        if resolve_path(candidate, &value)
            .is_ok_and(|field| field.is_list() || field.kind() != Kind::String)
        {
            self.refuse(
                Rule::A5,
                site,
                format!("value_field {value:?} is not a singular string, so lookup_method cannot take it as a key"),
            );
        }
    }

    /// Whether `lookup` is the batch get of `candidate` under the action's own
    /// authorization.
    fn looks_up(
        &self,
        action: &Action,
        lookup: &str,
        candidate: &MessageDescriptor,
    ) -> Result<(), String> {
        let method = action
            .descriptor
            .parent_service()
            .methods()
            .find(|method| method.name() == lookup)
            .ok_or("names a method the service does not declare")?;
        let item = batch_get_item(&method)?;
        if item.full_name() != candidate.full_name() {
            return Err(format!(
                "answers {}, not the candidate {}",
                item.full_name(),
                candidate.full_name()
            ));
        }
        if method.is_client_streaming() || method.is_server_streaming() {
            return Err("is not unary".to_owned());
        }
        if idempotency_level(&method) != NO_SIDE_EFFECTS {
            return Err("is not NO_SIDE_EFFECTS".to_owned());
        }
        let authz = Some(&self.ext.authz);
        if authorization(&method, authz) != authorization(&action.descriptor, authz)
            || self.audience(&method) != self.audience(&action.descriptor)
        {
            return Err("does not keep the authorization of the action".to_owned());
        }
        Ok(())
    }

    /// What else in an `AuthzRule` decides who may call or what the handler
    /// does: `consumer_permission`, `admits` and `owner_relayed_person`.
    fn audience(&self, method: &MethodDescriptor) -> (String, BTreeSet<String>, bool) {
        let options = method.options();
        let value = options.get_extension(&self.ext.authz);
        let Some(rule) = value.as_message() else {
            return Default::default();
        };
        let admits = strings(rule, "admits").into_iter().collect();
        let relayed = rule
            .get_field_by_name("owner_relayed_person")
            .and_then(|v| v.as_bool())
            .unwrap_or_default();
        (string(rule, "consumer_permission"), admits, relayed)
    }

    /// A6: nothing reachable from `root` is an untyped payload.
    fn untyped(&mut self, site: &str, root: &MessageDescriptor) {
        if UNTYPED.contains(&root.full_name()) {
            self.refuse(Rule::A6, site, format!("{} is untyped", root.full_name()));
            return;
        }
        walk_messages(root, |message| {
            let mut next_messages = Vec::new();
            for field in message.fields() {
                let Kind::Message(next) = field.kind() else {
                    continue;
                };
                if UNTYPED.contains(&next.full_name()) {
                    self.refuse(
                        Rule::A6,
                        site,
                        format!("{} reaches {}", field.full_name(), next.full_name()),
                    );
                } else {
                    next_messages.push(next);
                }
            }
            next_messages
        });
    }

    /// C1: every field of `root`, at every depth through messages of the
    /// product's own files, carries a classification other than UNSPECIFIED.
    /// A message of another file is classified at the field and not entered.
    fn classified(&mut self, site: &str, root: &MessageDescriptor) {
        walk_messages(root, |message| {
            let mut next_messages = Vec::new();
            for field in message.fields() {
                let options = field.options();
                let class = if options.has_extension(&self.ext.classification) {
                    options
                        .get_extension(&self.ext.classification)
                        .as_enum_number()
                        .unwrap_or_default()
                } else {
                    0
                };
                if class == 0 {
                    self.refuse(
                        Rule::C1,
                        site,
                        format!("field {} is unclassified", field.full_name()),
                    );
                }
                let target = match field.kind() {
                    Kind::Message(entry) if field.is_map() => {
                        match entry.map_entry_value_field().kind() {
                            Kind::Message(value) => Some(value),
                            _ => None,
                        }
                    }
                    Kind::Message(next) => Some(next),
                    _ => None,
                };
                if let Some(next) = target {
                    if self.own_files.contains(next.parent_file().name()) {
                        next_messages.push(next);
                    }
                }
            }
            next_messages
        });
    }

    fn subject_checks(&mut self) {
        let surface = self.surface;
        let mut kinds = BTreeSet::new();
        for (method, mark) in &surface.marks {
            let site = format!("subject check {method}");
            for (rule, detail) in subject_check::refusals(mark) {
                self.refuse(rule, &site, detail);
            }
            if let Some(kind) = subject_check::checked_kind(mark)
                && !kinds.insert(kind.clone())
            {
                self.refuse(
                    Rule::S1,
                    &site,
                    format!("kind {kind:?} is already checked by another read"),
                );
            }
        }
    }

    /// Check every template and return the resolved ones.
    fn templates(&mut self) -> Vec<DynamicMessage> {
        let surface = self.surface;
        let mut names = BTreeSet::new();
        let mut out = Vec::new();
        for template in &surface.templates {
            let name = string(template, "name");
            if !names.insert(name.clone()) {
                self.refuse(Rule::M1, &format!("template {name}"), "name declared twice");
            }
            self.template(&name, template);
            let mut template = template.clone();
            self.resolve(&mut template);
            out.push(template);
        }
        out
    }

    fn template(&mut self, name: &str, template: &DynamicMessage) {
        let site = format!("template {name}");
        if name.is_empty() || !has_label(template) {
            self.refuse(Rule::M1, &site, "a template needs a name and a label");
        }
        let doc = sub(template, "document")
            .unwrap_or_else(|| DynamicMessage::new(shipped("bones.v1.AutomationDocument")));
        self.document(&site, &doc, None);
    }

    fn document(&mut self, site: &str, doc: &DynamicMessage, phase: Option<DocumentPhase>) {
        let handles = subs(doc, "handles");
        let trigger = sub(doc, "trigger");
        let trigger_message = trigger.as_ref().and_then(|r| self.trigger_of(site, r));
        if trigger.is_none() && handles.is_empty() {
            self.refuse(
                Rule::D1,
                site,
                "the document names neither a trigger nor handles",
            );
        }
        self.matches(site, &handles);
        let steps = subs(doc, "steps");
        if steps.is_empty() {
            self.refuse(Rule::M1, site, "the document has no steps");
        }
        if phase.is_none() && !subs(doc, "arguments").is_empty() {
            self.refuse(Rule::D6, site, "a template carries no arguments");
        }
        self.task_sources(
            site,
            &steps,
            &handles,
            trigger.as_ref(),
            trigger_message.as_ref(),
        );
        let mut scope = Scope {
            trigger: trigger_message,
            params: self.parameters(site, doc),
            earlier: BTreeMap::new(),
            ids: steps.iter().map(|s| string(s, "id")).collect(),
        };
        if let Some(phase) = phase {
            self.arguments(site, doc, &scope.params, phase);
        }
        for step in &steps {
            let id = string(step, "id");
            let step_site = format!("{site} step {id}");
            if scope.earlier.contains_key(&id) {
                self.refuse(Rule::D3, &step_site, "the step id is used twice");
            }
            let output = self.step(&step_site, step, &scope);
            scope.earlier.insert(id, output);
        }
    }

    /// D7: every match says what it takes and how a run starts on it.
    fn matches(&mut self, site: &str, handles: &[DynamicMessage]) {
        if handles.len() > MAX_MATCH_ITEMS {
            self.refuse(Rule::D7, site, "the document has more than 20 matches");
        }
        for (index, task) in handles.iter().enumerate() {
            let site = format!("{site} match {}", index + 1);
            self.unknown_fields(&site, task);
            let labels: Vec<(String, String)> = strings(task, "labels")
                .into_iter()
                .map(|label| (String::new(), label))
                .collect();
            let mut subjects = Vec::new();
            for subject in subs(task, "subjects") {
                self.unknown_fields(&site, &subject);
                self.own_named(&site, &subject);
                subjects.push(self.subject_kind(&subject));
            }
            if labels.is_empty() && subjects.is_empty() {
                self.refuse(Rule::D7, &site, "the match names no label and no subject");
            }
            if !TASK_STARTS.contains(&enum_number(task, "start")) {
                self.refuse(Rule::D7, &site, "start is unspecified or unknown");
            }
            self.match_values(&site, "label", &labels);
            self.match_values(&site, "subject kind", &subjects);
        }
    }

    /// D7 for one list of a match: `(product, value)` pairs.
    fn match_values(&mut self, site: &str, what: &str, values: &[(String, String)]) {
        if values.len() > MAX_MATCH_ITEMS {
            self.refuse(Rule::D7, site, format!("more than 20 {what}s"));
        }
        let mut seen = BTreeSet::new();
        for pair in values {
            let value = &pair.1;
            if !is_lower_snake_case(value) {
                self.refuse(
                    Rule::D7,
                    site,
                    format!("{what} {value:?} is not lower_snake_case"),
                );
            }
            if value == "any" || value == "none" {
                self.refuse(Rule::D7, site, format!("{what} {value:?} is reserved"));
            }
            if !seen.insert(pair) {
                self.refuse(Rule::D7, site, format!("{what} {value:?} is listed twice"));
            }
        }
    }

    fn unknown_fields(&mut self, site: &str, message: &DynamicMessage) {
        if message.unknown_fields().next().is_some() {
            let name = message.descriptor().name().to_owned();
            self.refuse(Rule::D7, site, format!("{name} carries an unknown field"));
        }
    }

    /// M1: a build's subject kinds leave the declaring product empty, as its
    /// references do.
    fn own_named(&mut self, site: &str, subject: &DynamicMessage) {
        let product = string(subject, "product");
        if self.admitted.is_none() && !product.is_empty() && product == self.product {
            self.refuse(
                Rule::M1,
                site,
                format!("a subject of the declaring product leaves product empty, not {product:?}"),
            );
        }
    }

    /// `product` with empty read as the declaring product.
    fn product_of(&self, message: &DynamicMessage) -> String {
        let product = string(message, "product");
        if product.is_empty() {
            self.product.to_owned()
        } else {
            product
        }
    }

    fn subject_kind(&self, subject: &DynamicMessage) -> (String, String) {
        (self.product_of(subject), string(subject, "kind"))
    }

    /// D8: what a step reads from the task, and what a document that takes
    /// tasks reads from its trigger. Runs over every binding, those of another
    /// product's actions included.
    fn task_sources(
        &mut self,
        site: &str,
        steps: &[DynamicMessage],
        handles: &[DynamicMessage],
        trigger: Option<&DynamicMessage>,
        event: Option<&MessageDescriptor>,
    ) {
        // Once per document: matches and bindings are both the author's to
        // count, so no binding may walk the matches.
        let common = self.common_subjects(handles);
        for step in steps {
            let Some(action) = sub(step, "action") else {
                continue;
            };
            let site = format!("{site} step {}", string(step, "id"));
            for binding in subs(&action, "inputs") {
                match case(&binding, "source") {
                    Some((source, _)) if source == "trigger_field" && !handles.is_empty() => {
                        self.refuse(
                            Rule::D8,
                            &site,
                            "a document with handles binds no trigger_field",
                        );
                    }
                    Some((source, Value::Message(subject))) if source == "task_subject" => {
                        self.task_subject(&site, &subject, &common, trigger, event);
                    }
                    _ => {}
                }
            }
        }
    }

    /// The subject kinds every match takes; none without a match.
    fn common_subjects(&self, handles: &[DynamicMessage]) -> BTreeSet<(String, String)> {
        let mut matches = handles.iter().map(|task| {
            subs(task, "subjects")
                .iter()
                .map(|s| self.subject_kind(s))
                .collect::<BTreeSet<_>>()
        });
        let first = matches.next().unwrap_or_default();
        matches.fold(first, |common, next| {
            common.intersection(&next).cloned().collect()
        })
    }

    fn task_subject(
        &mut self,
        site: &str,
        subject: &DynamicMessage,
        common: &BTreeSet<(String, String)>,
        trigger: Option<&DynamicMessage>,
        event: Option<&MessageDescriptor>,
    ) {
        self.unknown_fields(site, subject);
        self.own_named(site, subject);
        let wanted = self.subject_kind(subject);
        let kind = &wanted.1;
        if !common.contains(&wanted) {
            self.refuse(
                Rule::D8,
                site,
                format!("task subject {kind:?} is not a subject of every match"),
            );
        }
        let Some(trigger) = trigger else {
            return;
        };
        if self.product_of(trigger) != wanted.0 {
            self.refuse(
                Rule::D8,
                site,
                format!("the trigger and task subject {kind:?} are of different products"),
            );
            return;
        }
        // Another product's event is read once its manifest is admitted.
        let Some(event) = event else {
            return;
        };
        let identified = ["id", "key"].iter().any(|suffix| {
            event
                .get_field_by_name(&format!("{kind}_{suffix}"))
                .is_some_and(|field| identifies(&field))
        });
        if !identified {
            self.refuse(
                Rule::D8,
                site,
                format!(
                    "{} has no singular PUBLIC or INTERNAL string {kind}_id or {kind}_key",
                    event.full_name()
                ),
            );
        }
    }

    fn trigger_of(&mut self, site: &str, reference: &DynamicMessage) -> Option<MessageDescriptor> {
        let surface = self.reference_surface(site, reference)?;
        let event = string(reference, "event");
        let found = surface.triggers.get(&event).map(|t| t.message.clone());
        if found.is_none() {
            self.refuse(
                Rule::D1,
                site,
                format!("{event:?} is not a declared trigger at {site}"),
            );
        }
        found
    }

    fn action_of(&mut self, site: &str, reference: &DynamicMessage) -> Option<&'a Action> {
        let surface = self.reference_surface(site, reference)?;
        let method = string(reference, "method");
        let found = surface.actions.get(&method);
        if found.is_none() {
            self.refuse(
                Rule::D1,
                site,
                format!("{method:?} is not a declared action at {site}"),
            );
        }
        found
    }

    fn reference_surface(&mut self, site: &str, reference: &DynamicMessage) -> Option<&'a Surface> {
        let product = string(reference, "product");
        if product.is_empty() {
            return Some(self.surface);
        }
        let Some(admitted) = self.admitted else {
            // A product's own declarations never carry its name, so its build
            // checks them without its identity and a rename touches no proto.
            if product == self.product {
                self.refuse(
                    Rule::M1,
                    site,
                    format!(
                        "a reference to the declaring product leaves product empty, not {product:?}"
                    ),
                );
            }
            return None;
        };
        if product == self.product {
            return Some(self.surface);
        }
        let found = admitted.get(&product);
        if found.is_none() {
            self.refuse(
                Rule::D1,
                site,
                format!("product {product:?} has no admitted manifest"),
            );
        }
        found
    }

    fn arguments(
        &mut self,
        site: &str,
        doc: &DynamicMessage,
        params: &BTreeMap<String, Option<Shape>>,
        phase: DocumentPhase,
    ) {
        let mut supplied = BTreeSet::new();
        for argument in subs(doc, "arguments") {
            let name = string(&argument, "parameter");
            let asite = format!("{site} argument {name}");
            if !supplied.insert(name.clone()) {
                self.refuse(Rule::D6, &asite, "the argument is supplied twice");
            }
            match params.get(&name) {
                None => self.refuse(Rule::D6, &asite, "the parameter is not declared"),
                Some(shape) => {
                    let value = sub(&argument, "value").and_then(|v| literal_shape(&v));
                    if shape.is_none() || value != *shape {
                        self.refuse(
                            Rule::D6,
                            &asite,
                            "the argument does not match the parameter's type",
                        );
                    }
                }
            }
        }
        if phase == DocumentPhase::Publish {
            for parameter in subs(doc, "parameters") {
                let name = string(&parameter, "name");
                let required = parameter
                    .get_field_by_name("required")
                    .and_then(|v| v.as_bool())
                    .unwrap_or_default();
                if required
                    && !supplied.contains(&name)
                    && !parameter.has_field_by_name("default_value")
                {
                    self.refuse(
                        Rule::D6,
                        &format!("{site} parameter {name}"),
                        "a required parameter has neither argument nor default at publish",
                    );
                }
            }
        }
    }

    fn parameters(&mut self, site: &str, doc: &DynamicMessage) -> BTreeMap<String, Option<Shape>> {
        let mut params = BTreeMap::new();
        for parameter in subs(doc, "parameters") {
            let name = string(&parameter, "name");
            let psite = format!("{site} parameter {name}");
            if params.contains_key(&name) {
                self.refuse(Rule::D5, &psite, "the parameter is named twice");
            }
            if !has_label(&parameter) {
                self.refuse(Rule::M1, &psite, "a parameter needs a label");
            }
            let shape = self.parameter_shape(&psite, &parameter);
            if let Some(default) = sub(&parameter, "default_value") {
                if shape.is_none() || literal_shape(&default) != shape {
                    self.refuse(
                        Rule::D6,
                        &psite,
                        "the default does not match the parameter's type",
                    );
                }
            }
            params.insert(name, shape);
        }
        params
    }

    fn parameter_shape(&mut self, site: &str, parameter: &DynamicMessage) -> Option<Shape> {
        let Some((kind, Value::Message(body))) = case(parameter, "type") else {
            self.refuse(Rule::U1, site, "the parameter has no type");
            return None;
        };
        match kind.as_str() {
            "integer" => Some(Shape::Integer),
            "boolean" => Some(Shape::Boolean),
            "choice" => {
                let values: Vec<String> = subs(&body, "choices")
                    .iter()
                    .map(|c| string(c, "value"))
                    .collect();
                let unique: BTreeSet<&String> = values.iter().collect();
                if values.is_empty() || unique.len() != values.len() {
                    self.refuse(
                        Rule::D5,
                        site,
                        "a choice needs at least one value, all unique",
                    );
                }
                Some(Shape::Text)
            }
            "entity" => {
                let resolver = sub(&body, "resolver")
                    .unwrap_or_else(|| DynamicMessage::new(shipped("bones.v1.ActionRef")));
                if let Some(action) = self.action_of(site, &resolver) {
                    if !action.declaration.has_field_by_name("resolves") {
                        self.refuse(
                            Rule::D5,
                            site,
                            "the resolver action does not declare resolves",
                        );
                    }
                }
                Some(Shape::Text)
            }
            _ => Some(Shape::Text),
        }
    }

    fn step(
        &mut self,
        site: &str,
        step: &DynamicMessage,
        scope: &Scope,
    ) -> Option<MessageDescriptor> {
        let Some((_, Value::Message(body))) = case(step, "kind") else {
            self.refuse(Rule::U1, site, "the step has no kind");
            return None;
        };
        let reference = sub(&body, "action")
            .unwrap_or_else(|| DynamicMessage::new(shipped("bones.v1.ActionRef")));
        let action = self.action_of(site, &reference)?;
        if action.flag("person_reserved") {
            self.refuse(Rule::D2, site, "the action is person_reserved");
        }
        let request = action.descriptor.input();
        let mut seen = BTreeSet::new();
        for binding in subs(&body, "inputs") {
            let field = string(&binding, "field");
            if !seen.insert(field.clone()) {
                self.refuse(Rule::D4, site, format!("field {field:?} is bound twice"));
            }
            self.binding(site, &request, &binding, scope);
        }
        Some(action.descriptor.output())
    }

    fn binding(
        &mut self,
        site: &str,
        request: &MessageDescriptor,
        binding: &DynamicMessage,
        scope: &Scope,
    ) {
        let field = string(binding, "field");
        let destination = match resolve_path(request, &field) {
            Ok(f) => f,
            Err(why) => return self.refuse(Rule::D4, site, format!("input {field:?}: {why}")),
        };
        let Some((source, value)) = case(binding, "source") else {
            return self.refuse(Rule::U1, site, format!("input {field:?} has no source"));
        };
        match value {
            Value::String(text) if source == "trigger_field" => {
                if let Some(message) = &scope.trigger {
                    self.same_type(site, &destination, message, &text);
                }
            }
            Value::String(name) => match scope.params.get(&name) {
                None => self.refuse(
                    Rule::D5,
                    site,
                    format!("parameter {name:?} is not declared"),
                ),
                Some(shape) => {
                    if shape.is_none() || *shape != field_shape(&destination) {
                        self.refuse(
                            Rule::D4,
                            site,
                            format!("input {field:?} and parameter {name:?} differ in type"),
                        );
                    }
                }
            },
            Value::Message(body) if source == "step_output" => {
                let step = string(&body, "step");
                match scope.earlier.get(&step) {
                    None => {
                        let why = if scope.ids.contains(&step) {
                            "the step itself or a later one"
                        } else {
                            "no step of the document"
                        };
                        self.refuse(
                            Rule::D3,
                            site,
                            format!("input {field:?} reads {step:?}, {why}"),
                        );
                    }
                    Some(None) => {}
                    Some(Some(response)) => {
                        self.same_type(site, &destination, response, &string(&body, "field"));
                    }
                }
            }
            Value::Message(_) if source == "task_subject" => {
                if field_shape(&destination) != Some(Shape::Text) {
                    self.refuse(
                        Rule::D8,
                        site,
                        format!(
                            "input {field:?} takes a task subject and is not a singular string"
                        ),
                    );
                }
            }
            Value::Message(literal) => {
                let shape = literal_shape(&literal);
                if shape.is_none() || shape != field_shape(&destination) {
                    self.refuse(
                        Rule::D4,
                        site,
                        format!("input {field:?} and its literal differ in type"),
                    );
                }
            }
            _ => {}
        }
    }

    fn same_type(
        &mut self,
        site: &str,
        destination: &FieldDescriptor,
        message: &MessageDescriptor,
        path: &str,
    ) {
        match resolve_path(message, path) {
            Err(why) => self.refuse(Rule::D4, site, format!("source {path:?}: {why}")),
            Ok(source) => {
                let same = if self.admitted.is_some() {
                    same_field_type(&source, destination, &mut BTreeSet::new())
                } else {
                    source.kind() == destination.kind() && source.is_list() == destination.is_list()
                };
                if !same {
                    self.refuse(
                        Rule::D4,
                        site,
                        format!(
                            "input {:?} and source {path:?} differ in type",
                            destination.name()
                        ),
                    );
                }
            }
        }
    }

    /// Fill every empty product with the declaring product and order each
    /// step's inputs by field.
    fn resolve(&self, template: &mut DynamicMessage) {
        let product = self.product;
        let fill = |reference: &mut DynamicMessage| {
            if string(reference, "product").is_empty() {
                reference.set_field_by_name("product", Value::String(product.to_owned()));
            }
        };
        let Some(doc) = msg_mut(template, "document") else {
            return;
        };
        if let Some(trigger) = msg_mut(doc, "trigger") {
            fill(trigger);
        }
        for task in list_mut(doc, "handles") {
            for subject in list_mut(task, "subjects") {
                fill(subject);
            }
        }
        for parameter in list_mut(doc, "parameters") {
            if let Some(resolver) =
                msg_mut(parameter, "entity").and_then(|e| msg_mut(e, "resolver"))
            {
                fill(resolver);
            }
        }
        for step in list_mut(doc, "steps") {
            let Some(action) = msg_mut(step, "action") else {
                continue;
            };
            if let Some(reference) = msg_mut(action, "action") {
                fill(reference);
            }
            if let Some(inputs) = action
                .get_field_by_name_mut("inputs")
                .and_then(Value::as_list_mut)
            {
                inputs.sort_by_cached_key(|v| v.as_message().map(|m| string(m, "field")));
                for input in inputs.iter_mut().filter_map(Value::as_message_mut) {
                    if let Some(subject) = msg_mut(input, "task_subject") {
                        fill(subject);
                    }
                }
            }
        }
    }
}

pub(crate) fn check_document_inner(input: &DocumentInput<'_>) -> Result<(), DocumentError> {
    if input.product.is_empty() {
        return Err(DocumentError::Input(
            "declaring product is empty".to_owned(),
        ));
    }
    let document = DynamicMessage::decode(shipped("bones.v1.AutomationDocument"), input.document)
        .map_err(|e| DocumentError::Undecodable(e.to_string()))?;
    let mut admitted = BTreeMap::new();
    for (index, bytes) in input.manifests.iter().enumerate() {
        let invalid = |detail| DocumentError::Manifest { index, detail };
        let header = crate::read_header(bytes).map_err(|e| invalid(e.to_string()))?;
        if header.product.is_empty() {
            return Err(invalid("manifest product is empty".to_owned()));
        }
        let manifest = DynamicMessage::decode(shipped("bones.v1.AutomationManifest"), *bytes)
            .map_err(|e| invalid(e.to_string()))?;
        let surface = Surface::from_manifest(&manifest).map_err(invalid)?;
        if admitted.insert(header.product.clone(), surface).is_some() {
            return Err(DocumentError::Input(format!(
                "product {:?} has more than one admitted manifest",
                header.product
            )));
        }
    }
    let surface = admitted.get(input.product).ok_or_else(|| {
        DocumentError::Input(format!(
            "declaring product {:?} has no admitted manifest",
            input.product
        ))
    })?;
    let ext = Extensions::find(crate::pool::shipped_pool())
        .expect("the shipped protos declare the automation extensions");
    let mut checker = Checker::new(input.product, surface, &ext, BTreeSet::new());
    checker.admitted = Some(&admitted);
    checker.document("document", &document, Some(input.phase));
    if checker.refusals.is_empty() {
        Ok(())
    } else {
        Err(DocumentError::Refused(checker.refusals))
    }
}

/// Compare field types across independently compiled product pools. Named
/// types retain nominal identity, and their definitions must agree, including
/// definitions reached through fields. Map entry names are synthetic.
fn same_field_type(
    source: &FieldDescriptor,
    destination: &FieldDescriptor,
    seen: &mut BTreeSet<String>,
) -> bool {
    if source.is_list() != destination.is_list() || source.is_map() != destination.is_map() {
        return false;
    }
    if source.is_map() {
        let (Kind::Message(a), Kind::Message(b)) = (source.kind(), destination.kind()) else {
            return false;
        };
        return a
            .fields()
            .zip(b.fields())
            .all(|(a, b)| same_field_type(&a, &b, seen));
    }
    match (source.kind(), destination.kind()) {
        (Kind::Message(a), Kind::Message(b)) => {
            if a.full_name() != b.full_name() || a.descriptor_proto() != b.descriptor_proto() {
                return false;
            }
            if !seen.insert(a.full_name().to_owned()) {
                return true;
            }
            a.fields()
                .zip(b.fields())
                .all(|(a, b)| same_field_type(&a, &b, seen))
        }
        (Kind::Enum(a), Kind::Enum(b)) => {
            a.full_name() == b.full_name() && a.enum_descriptor_proto() == b.enum_descriptor_proto()
        }
        (a, b) => a == b,
    }
}

fn literal_shape(value: &DynamicMessage) -> Option<Shape> {
    match case(value, "kind")?.0.as_str() {
        "text" => Some(Shape::Text),
        "integer" => Some(Shape::Integer),
        _ => Some(Shape::Boolean),
    }
}

fn field_shape(field: &FieldDescriptor) -> Option<Shape> {
    if field.is_list() || field.is_map() {
        return None;
    }
    match field.kind() {
        Kind::String => Some(Shape::Text),
        Kind::Bool => Some(Shape::Boolean),
        Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64 => Some(Shape::Integer),
        _ => None,
    }
}

pub(crate) fn is_lower_snake_case(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_lowercase())
        && value.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Whether a trigger field can name a task's subject: a singular string
/// classified PUBLIC or INTERNAL.
fn identifies(field: &FieldDescriptor) -> bool {
    // The field may come from an admitted manifest's pool, so the extension is
    // looked up there.
    let Some(classification) = field
        .parent_pool()
        .get_extension_by_name("bones.v1.classification")
    else {
        return false;
    };
    let options = field.options();
    field_shape(field) == Some(Shape::Text)
        && options.has_extension(&classification)
        && options
            .get_extension(&classification)
            .as_enum_number()
            .is_some_and(|class| OPEN_CLASSIFICATIONS.contains(&class))
}

/// The field a dot-separated path names, descending only through singular
/// message-typed fields.
fn resolve_path(message: &MessageDescriptor, path: &str) -> Result<FieldDescriptor, String> {
    let mut current = message.clone();
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let field = current
            .get_field_by_name(segment)
            .ok_or_else(|| format!("{} has no field {segment:?}", current.full_name()))?;
        if segments.peek().is_none() {
            return Ok(field);
        }
        match field.kind() {
            Kind::Message(next) if !field.is_list() && !field.is_map() => current = next,
            _ => {
                return Err(format!(
                    "{segment:?} is not a singular message to descend into"
                ));
            }
        }
    }
    unreachable!("a split path has at least one segment")
}

/// Visit `root` and every message `step` returns, each once. `step` sees a
/// message and names the messages to visit next.
fn walk_messages(
    root: &MessageDescriptor,
    mut step: impl FnMut(&MessageDescriptor) -> Vec<MessageDescriptor>,
) {
    let mut seen = BTreeSet::new();
    let mut pending = vec![root.clone()];
    while let Some(message) = pending.pop() {
        if seen.insert(message.full_name().to_owned()) {
            pending.extend(step(&message));
        }
    }
}

// SPDX-License-Identifier: MIT
//! The `l2-methods.json` document: which wasm export serves which endpoints,
//! what the TypeScript method is called, and which client Type, surface and
//! kind it belongs to.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{Client, Constructor, Export, Model, Param};
use crate::names::{NameError, export_name};
use crate::ty::{HandleKind, Return};

/// The schema id of the document.
pub const SCHEMA: &str = "api-bones.l2-methods/v1";

/// What the SPEC states that the document is built against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecL2Methods {
    /// The ids of `sdk_surfaces`.
    pub surfaces: BTreeSet<String>,
    /// For each surface id, and within it each endpoint (`pkg.Svc/Method`), the
    /// names its `l2_methods` entry lists under `rust`, each `Type.method` or a
    /// bare `method`. An export is looked up only among the endpoints of its
    /// own surface.
    pub endpoints: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// The ids of the surfaces whose targets do not list the package the
    /// document is built for. Their exports belong to other packages and are
    /// left out of the document and of the wrapper.
    pub unlisted: BTreeSet<String>,
}

impl SpecL2Methods {
    /// Whether the package is a target of `surface`, so that its exports are
    /// part of the package.
    #[must_use]
    pub fn lists(&self, surface: &str) -> bool {
        !self.unlisted.contains(surface)
    }

    /// The spec of a package that carries exactly the `carried` surfaces: every
    /// other surface an export of `model` is on is unlisted.
    #[must_use]
    pub fn carrying<'a>(model: &Model, carried: impl IntoIterator<Item = &'a str>) -> Self {
        let carried: BTreeSet<&str> = carried.into_iter().collect();
        let unlisted = model
            .clients
            .iter()
            .flat_map(|client| client.exports.iter())
            .map(|export| export.surface.as_str())
            .chain(model.constructors.iter().map(|c| c.surface.as_str()))
            .filter(|surface| !carried.contains(surface))
            .map(str::to_owned)
            .collect();
        Self {
            unlisted,
            ..Self::default()
        }
    }

    /// `model` reduced to what the package carries: each export of an unlisted
    /// surface is dropped, and so is a client left with no export when it had
    /// some. A client that never had an export is kept. A credential object
    /// that no carried export returns, accepts or belongs to is no object of
    /// the result, and its client is dropped. Any other object whose client is
    /// dropped, and that no carried export returns or accepts, is none of the
    /// result either.
    ///
    /// A host interface no carried export takes is none of the result, and
    /// neither is a `pub` field whose type or held type is none of it.
    #[must_use]
    pub fn scope(&self, model: &Model) -> Model {
        self.reduce(model, false)
    }

    /// [`Self::scope`] with the gated exports kept: what the test-only entry of
    /// a package carries.
    #[must_use]
    pub fn scope_test_only(&self, model: &Model) -> Model {
        self.reduce(model, true)
    }

    fn carries(&self, export: &Export, gated: bool) -> bool {
        self.lists(&export.surface) && (gated || export.gate.is_none())
    }

    fn reduce(&self, model: &Model, gated: bool) -> Model {
        let reached = self.reached_objects(model, gated);
        let (credential_objects, unreached): (Vec<_>, Vec<_>) = model
            .credential_objects
            .iter()
            .cloned()
            .partition(|name| reached.contains(name.as_str()));
        let clients = model
            .clients
            .iter()
            .filter(|client| !(client.object && unreached.contains(&client.ty)))
            .filter_map(|client| {
                let exports: Vec<_> = client
                    .exports
                    .iter()
                    .filter(|export| self.carries(export, gated))
                    .cloned()
                    .collect();
                (!exports.is_empty() || client.exports.is_empty()).then(|| Client {
                    exports,
                    ..client.clone()
                })
            })
            .collect::<Vec<_>>();
        let taken: BTreeSet<String> = clients
            .iter()
            .flat_map(|client| &client.exports)
            .flat_map(|export| export.input.params())
            .filter_map(Param::host_name)
            .collect();
        let hosts = model
            .hosts
            .iter()
            .filter(|host| taken.contains(&host.name))
            .cloned()
            .collect();
        let had_exports = |name: &str| {
            model
                .clients
                .iter()
                .any(|client| client.object && client.ty == name && !client.exports.is_empty())
        };
        let objects: Vec<String> = model
            .objects
            .iter()
            .filter(|name| !unreached.contains(name))
            .filter(|name| reached.contains(name.as_str()) || !had_exports(name))
            .cloned()
            .collect();
        let openers = model
            .openers
            .iter()
            .filter(|opener| holds(&clients, &opener.client, &opener.method))
            .cloned()
            .collect();
        let bins = model
            .bins
            .iter()
            .filter(|bin| holds(&clients, &bin.client, &bin.method))
            .cloned()
            .collect();
        let statics = model
            .statics
            .iter()
            .filter(|held| objects.contains(&held.ty))
            .cloned()
            .collect();
        let object_fields = model
            .object_fields
            .iter()
            .filter(|field| objects.contains(&field.ty) && objects.contains(&field.of))
            .cloned()
            .collect();
        let env_exports = model
            .env_exports
            .iter()
            .filter(|(ty, method)| holds(&clients, ty, method))
            .cloned()
            .collect();
        let (shared, constructors) = self.opened(model, &clients);
        Model {
            clients,
            objects,
            credential_objects,
            hosts,
            openers,
            bins,
            statics,
            object_fields,
            env_exports,
            shared,
            constructors,
            ..model.clone()
        }
    }

    /// The `shared` clients of `model` and the constructors that are kept with
    /// the `clients` the package carries: a constructor needs its surface
    /// listed and both of its clients kept.
    fn opened(&self, model: &Model, clients: &[Client]) -> (Vec<String>, Vec<Constructor>) {
        let kept = |name: &str| clients.iter().any(|client| client.ty == name);
        let shared = model
            .shared
            .iter()
            .filter(|name| kept(name.as_str()))
            .cloned();
        let constructors = model.constructors.iter().filter(|constructor| {
            self.lists(&constructor.surface) && kept(&constructor.target) && kept(&constructor.arg)
        });
        (shared.collect(), constructors.cloned().collect())
    }

    /// The names of the object types a carried export returns, accepts or
    /// belongs to.
    fn reached_objects<'a>(&self, model: &'a Model, gated: bool) -> BTreeSet<&'a str> {
        let mut reached = BTreeSet::new();
        for client in &model.clients {
            for export in client.exports.iter().filter(|e| self.carries(e, gated)) {
                if client.object {
                    reached.insert(client.ty.as_str());
                }
                if let Return::Object { name, .. } = &export.ret {
                    reached.insert(name.as_str());
                }
                reached.extend(
                    export
                        .input
                        .params()
                        .iter()
                        .filter(|param| param.object)
                        .map(|param| param.ty.trim_start_matches('&').trim()),
                );
            }
        }
        reached
    }
}

/// What shape of call an export is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum L2Kind {
    /// An async export returning `Result<T, E>`.
    Unary,
    /// A plain `fn` export returning `ListCall<T>`.
    List,
    /// A plain `fn` export returning `Batch<T>`.
    Batch,
    /// An async export returning `Stream<T>`.
    Stream,
    /// A sync export; it serves no endpoint, so its `endpoints` list is empty.
    Sync,
}

impl L2Kind {
    fn of(ret: &Return) -> Self {
        match ret {
            Return::Handle { kind, .. } => match kind {
                HandleKind::List => Self::List,
                HandleKind::Batch => Self::Batch,
                HandleKind::Stream => Self::Stream,
            },
            _ => Self::Unary,
        }
    }
}

/// One method of the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct L2Method {
    /// The wasm export, `<svc>__<Type>__<method>`.
    pub export: String,
    /// The client Type the method belongs to.
    #[serde(rename = "type")]
    pub ty: String,
    /// The Rust method name.
    pub rust: String,
    /// The TypeScript method.
    pub typescript: String,
    /// The `sdk_surfaces` id the method is exported on.
    pub surface: String,
    /// What shape of call the method is.
    pub kind: L2Kind,
    /// The endpoints the method calls, `pkg.Svc/Method`, sorted.
    pub endpoints: Vec<String>,
}

/// The document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct L2Methods {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// The SPEC `service`.
    pub service: String,
    /// The Layer 2 crate.
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// The npm package the wrapper publishes.
    pub package: String,
    /// The methods, sorted by export.
    pub methods: Vec<L2Method>,
}

impl L2Methods {
    /// The document as the text the snapshot holds: two-space indent and a
    /// final newline.
    ///
    /// # Panics
    ///
    /// Never: the document holds only strings.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("strings serialise");
        text.push('\n');
        text
    }

    /// Reads a snapshot.
    ///
    /// # Errors
    ///
    /// An [`L2ReadError`] naming the missing or malformed field, or the schema
    /// the document declares when it is not [`SCHEMA`]. A document of an older
    /// schema is refused, never read through.
    pub fn from_json(text: &str) -> Result<Self, L2ReadError> {
        let document: Self =
            serde_json::from_str(text).map_err(|e| L2ReadError::Malformed(e.to_string()))?;
        if document.schema == SCHEMA {
            Ok(document)
        } else {
            Err(L2ReadError::Schema(document.schema))
        }
    }
}

/// Why a snapshot cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L2ReadError {
    /// The text is not a document of the current shape; the message names the
    /// field.
    Malformed(String),
    /// The document declares another schema.
    Schema(String),
}

impl fmt::Display for L2ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(message) => write!(f, "not an `{SCHEMA}` snapshot: {message}"),
            Self::Schema(schema) => {
                write!(f, "snapshot schema is `{schema}`, expected `{SCHEMA}`")
            }
        }
    }
}

impl std::error::Error for L2ReadError {}

/// Why a document cannot be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L2Error {
    /// A part of an export name cannot be spelled.
    Name(NameError),
    /// An export names a surface the SPEC does not list.
    UnknownSurface {
        /// The Rust method.
        method: String,
        /// The surface it names.
        surface: String,
    },
    /// An export neither sync nor local that no `l2_methods` entry lists.
    NoEndpoint {
        /// The Rust method.
        method: String,
    },
    /// A `local` export an `l2_methods` entry of its surface lists.
    LocalListed {
        /// The Rust method.
        method: String,
    },
    /// Two exports share a name.
    DuplicateExport {
        /// The export name.
        export: String,
    },
    /// Two exports of one client Type share a TypeScript spelling.
    DuplicateTypescript {
        /// The client Type.
        ty: String,
        /// The TypeScript method.
        typescript: String,
    },
    /// A bare `rust` entry of a surface names a method that two or more client
    /// Types of that surface export.
    AmbiguousMethod {
        /// The surface.
        surface: String,
        /// The Rust method.
        method: String,
        /// The client Types that export it, sorted.
        types: Vec<String>,
    },
}

impl fmt::Display for L2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(error) => write!(f, "{error}"),
            Self::UnknownSurface { method, surface } => write!(
                f,
                "export `{method}` names surface `{surface}`, which `sdk_surfaces` does not list"
            ),
            Self::NoEndpoint { method } => write!(
                f,
                "export `{method}` is neither sync nor local and no `l2_methods` entry lists it under `rust`"
            ),
            Self::LocalListed { method } => write!(
                f,
                "export `{method}` is local, so it serves no endpoint, yet an `l2_methods` entry lists it under `rust`"
            ),
            Self::DuplicateExport { export } => write!(f, "export `{export}` is defined twice"),
            Self::DuplicateTypescript { ty, typescript } => write!(
                f,
                "two exports of `{ty}` are both the TypeScript method `{typescript}`"
            ),
            Self::AmbiguousMethod {
                surface,
                method,
                types,
            } => {
                let qualified: Vec<String> =
                    types.iter().map(|ty| format!("`{ty}.{method}`")).collect();
                write!(
                    f,
                    "surface `{surface}` lists `{method}` under `rust`, which {} client types export: write `Type.method` ({})",
                    types.len(),
                    qualified.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for L2Error {}

impl From<NameError> for L2Error {
    fn from(error: NameError) -> Self {
        Self::Name(error)
    }
}

/// Builds the document for one Layer 2 crate.
///
/// An export of a surface the package is not a target of
/// ([`SpecL2Methods::unlisted`]) is left out. Every `#[export(sync)]` (a
/// method taking `&self`, a static function or a constant) is listed with
/// kind `sync` and no endpoints; an `#[export(local)]` is listed with its call
/// kind and no endpoints; the constructor, build info and a function that backs
/// an `#[export(bin = "...")]` are no export and are not listed. A `rust` entry lists an export when it is `Type.method` of the
/// export or its bare method name.
///
/// # Errors
///
/// An [`L2Error`] for an export that names a surface the SPEC does not list, a
/// export neither sync nor local that no entry lists, a local export an entry
/// lists, a duplicate export, a TypeScript spelling
/// repeated within one client Type, a bare `rust` entry that names a method of
/// two or more client Types of one surface, or a part of a name that contains
/// `__`.
pub fn l2_methods(
    model: &Model,
    spec: &SpecL2Methods,
    service: &str,
    crate_name: &str,
    package: &str,
) -> Result<L2Methods, L2Error> {
    let mut methods = Vec::new();
    for client in &model.clients {
        for export in &client.exports {
            if !spec.surfaces.contains(&export.surface) {
                return Err(L2Error::UnknownSurface {
                    method: export.method.clone(),
                    surface: export.surface.clone(),
                });
            }
            if !spec.lists(&export.surface) || model.is_bin(&client.ty, &export.method) {
                continue;
            }
            let listed = listed_endpoints(model, spec, &client.ty, export)?;
            if export.local && !listed.is_empty() {
                return Err(L2Error::LocalListed {
                    method: export.method.clone(),
                });
            }
            let endpoints = if export.sync || export.local {
                Vec::new()
            } else if listed.is_empty() && export.gate.is_none() {
                return Err(L2Error::NoEndpoint {
                    method: export.method.clone(),
                });
            } else {
                listed
            };
            methods.push(L2Method {
                export: export_name(service, &client.ty, &export.method)?,
                ty: client.ty.clone(),
                rust: export.method.clone(),
                typescript: export.typescript_name(),
                surface: export.surface.clone(),
                kind: if export.sync {
                    L2Kind::Sync
                } else {
                    L2Kind::of(&export.ret)
                },
                endpoints,
            });
        }
    }
    for constructor in &model.constructors {
        if !spec.surfaces.contains(&constructor.surface) {
            return Err(L2Error::UnknownSurface {
                method: constructor.method.clone(),
                surface: constructor.surface.clone(),
            });
        }
        if !spec.lists(&constructor.surface) {
            continue;
        }
        methods.push(L2Method {
            export: export_name(service, &constructor.target, &constructor.method)?,
            ty: constructor.target.clone(),
            rust: constructor.method.clone(),
            typescript: constructor.typescript_name(),
            surface: constructor.surface.clone(),
            kind: L2Kind::Sync,
            endpoints: Vec::new(),
        });
    }
    methods.sort_by(|a, b| a.export.cmp(&b.export));
    let mut exports = BTreeSet::new();
    let mut spellings = BTreeSet::new();
    for method in &methods {
        if !exports.insert(&method.export) {
            return Err(L2Error::DuplicateExport {
                export: method.export.clone(),
            });
        }
        if !spellings.insert((&method.ty, &method.typescript)) {
            return Err(L2Error::DuplicateTypescript {
                ty: method.ty.clone(),
                typescript: method.typescript.clone(),
            });
        }
    }
    Ok(L2Methods {
        schema: SCHEMA.to_owned(),
        service: service.to_owned(),
        crate_name: crate_name.to_owned(),
        package: package.to_owned(),
        methods,
    })
}

/// The endpoints of its surface whose `rust` entry lists the export `export` of
/// the client Type `ty`, sorted.
fn listed_endpoints(
    model: &Model,
    spec: &SpecL2Methods,
    ty: &str,
    export: &Export,
) -> Result<Vec<String>, L2Error> {
    let mut listed = Vec::new();
    for (endpoint, rust) in spec.endpoints.get(&export.surface).into_iter().flatten() {
        let bare = rust.contains(&export.method);
        if bare {
            let types: BTreeSet<&str> = model
                .clients
                .iter()
                .filter(|client| {
                    client.exports.iter().any(|other| {
                        other.surface == export.surface && other.method == export.method
                    })
                })
                .map(|client| client.ty.as_str())
                .collect();
            if types.len() > 1 {
                return Err(L2Error::AmbiguousMethod {
                    surface: export.surface.clone(),
                    method: export.method.clone(),
                    types: types.into_iter().map(str::to_owned).collect(),
                });
            }
        }
        if bare
            || rust
                .iter()
                .any(|entry| entry.split_once('.') == Some((ty, export.method.as_str())))
        {
            listed.push(endpoint.clone());
        }
    }
    Ok(listed)
}

/// Whether `clients` hold the export `method` of the type `ty`.
fn holds(clients: &[Client], ty: &str, method: &str) -> bool {
    clients
        .iter()
        .any(|client| client.ty == ty && client.exports.iter().any(|e| e.method == method))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of a client `Kept` of surface `s` with an export of `s` and one
    /// of `t`; the text that follows adds exports and closes the `impl`.
    const KEPT_HEAD: &str = r#"
            #[client(surface = "s")]
            impl Kept {
                #[export] async fn fetch(&self) -> Result<generated::p::v1::R, Error> { body() }
                #[export(surface = "t")] async fn other(&self) -> Result<generated::p::v1::R, Error> { body() }
"#;

    #[test]
    fn a_pub_field_is_carried_only_with_both_of_its_objects() {
        let model = Model::from_source(
            r#"#[client(object)] pub struct Sdk { pub auth: Auth, pub admin: Admin }
            #[client(object)] pub struct Auth;
            #[client(object)] pub struct Admin;
            #[client(object, surface = "s")]
            impl Sdk { #[export] async fn fetch(&self) -> Result<generated::p::v1::R, Error> { body() } }
            #[client(object, surface = "s")]
            impl Auth { #[export] async fn login(&self) -> Result<generated::p::v1::R, Error> { body() } }
            #[client(object, surface = "t")]
            impl Admin { #[export] async fn purge(&self) -> Result<generated::p::v1::R, Error> { body() } }"#,
        )
        .expect("a model");
        let held = |carried: &[&str]| -> Vec<String> {
            SpecL2Methods::carrying(&model, carried.iter().copied())
                .scope(&model)
                .object_fields
                .into_iter()
                .map(|field| field.name)
                .collect()
        };
        assert_eq!(held(&["s", "t"]), ["auth", "admin"]);
        assert_eq!(held(&["s"]), ["auth"]);
        assert_eq!(held(&["t"]), Vec::<String>::new());
    }

    /// Each entry is (surface, endpoint, Rust names the endpoint lists).
    fn spec(entries: &[(&str, &str, &[&str])]) -> SpecL2Methods {
        let mut spec = SpecL2Methods {
            surfaces: ["s".to_owned(), "t".to_owned()].into_iter().collect(),
            endpoints: BTreeMap::new(),
            unlisted: BTreeSet::new(),
        };
        for (surface, endpoint, rust) in entries {
            spec.endpoints
                .entry((*surface).to_owned())
                .or_default()
                .insert(
                    (*endpoint).to_owned(),
                    rust.iter().map(|m| (*m).to_owned()).collect(),
                );
        }
        spec
    }

    fn build(source: &str, spec: &SpecL2Methods) -> Result<L2Methods, L2Error> {
        let model = Model::from_source(source).expect("a model");
        l2_methods(&model, spec, "api-bones-test", "test-l2", "@brefwiz/test")
    }

    const CLIENT: &str = r#"
        #[client(surface = "s")]
        impl ZClient {
            #[export] async fn zeta(&self) -> Result<generated::p::v1::R, Error> { body() }
            #[export] async fn alpha_beta(&self) -> Result<generated::p::v1::R, Error> { body() }
            #[export(sync)] fn label(&self) -> String { body() }
        }
    "#;

    /// Two Types share the surface `s`; each has one async export.
    const TWO_TYPES: &str = r#"
        #[client(surface = "s")]
        impl AClient {
            #[export] async fn fetch_one(&self) -> Result<generated::p::v1::R, Error> { body() }
        }
        #[client(surface = "s")]
        impl BClient {
            #[export] async fn watch_all(&self) -> Stream<generated::p::v1::R> { body() }
        }
    "#;

    const OPENED: &str = r#"
        #[client(surface = "s", shared)]
        impl SessionClient {
            #[export(sync)] fn ready(&self) -> bool { body() }
        }
        #[client(surface = "t")]
        impl AccessClient {
            #[export(sync)] fn label(&self) -> String { body() }
            #[export(sync, constructor, ffi = false)]
            pub fn over_session(session: &SessionClient) -> Self { body() }
        }
    "#;

    #[test]
    fn a_constructor_is_a_sync_method_without_endpoints() {
        let document = build(OPENED, &spec(&[])).expect("a document");
        let opened = document
            .methods
            .iter()
            .find(|m| m.rust == "over_session")
            .expect("the constructor is listed");
        assert_eq!(opened.export, "api_bones_test__AccessClient__over_session");
        assert_eq!(opened.ty, "AccessClient");
        assert_eq!(opened.typescript, "overSession");
        assert_eq!(opened.surface, "t");
        assert_eq!(opened.kind, L2Kind::Sync);
        assert_eq!(opened.endpoints, Vec::<String>::new());
    }

    #[test]
    fn a_constructor_of_a_surface_the_spec_does_not_list_is_refused() {
        let source = r#"
            #[client(surface = "s", shared)]
            impl SessionClient {
                #[export(sync)] fn ready(&self) -> bool { body() }
            }
            #[client(surface = "missing")]
            impl AccessClient {
                #[export(sync, surface = "t")] fn label(&self) -> String { body() }
                #[export(sync, constructor, ffi = false)]
                pub fn over_session(session: &SessionClient) -> Self { body() }
            }
        "#;
        let error = build(source, &spec(&[])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::UnknownSurface {
                method: "over_session".to_owned(),
                surface: "missing".to_owned()
            }
        );
        assert!(error.to_string().contains("does not list"));
    }

    #[test]
    fn a_constructor_of_an_unlisted_surface_is_left_out_of_the_document_and_the_scope() {
        let model = Model::from_source(OPENED).expect("a model");
        let mut carrying = spec(&[]);
        carrying.unlisted.insert("t".to_owned());
        let document = l2_methods(
            &model,
            &carrying,
            "api-bones-test",
            "test-l2",
            "@brefwiz/test",
        )
        .expect("a document");
        assert!(document.methods.iter().all(|m| m.rust != "over_session"));
        let scoped = carrying.scope(&model);
        assert_eq!(scoped.constructors, Vec::<Constructor>::new());
    }

    #[test]
    fn the_function_of_a_bin_is_no_method_of_the_document() {
        let source = r#"
            #[client(surface = "s", proto = generated::p::v1)]
            pub mod tools {
                #[export(local, bin = "do-it")]
                pub async fn run_it(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
                #[export(bin = "do-that")]
                pub async fn run_that(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
                #[export(local)]
                pub async fn plain(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
            }
        "#;
        let document = build(source, &spec(&[])).expect("local exports need no endpoint");
        let rust: Vec<&str> = document.methods.iter().map(|m| m.rust.as_str()).collect();
        assert_eq!(rust, ["plain"]);
    }

    #[test]
    fn a_sync_method_a_static_function_and_a_constant_are_listed_with_no_endpoint() {
        let source = r#"
            #[client(surface = "s", proto = generated::p::v1)]
            impl Tools {
                #[export(sync)] pub const LIMIT: u32 = 3;
                #[export(sync)] pub fn clamp(value: u32) -> u32 { body() }
                #[export(sync)] fn label(&self) -> String { body() }
            }
        "#;
        let document = build(source, &spec(&[])).expect("sync exports need no endpoint");
        let listed: Vec<_> = document
            .methods
            .iter()
            .map(|m| {
                (
                    m.export.as_str(),
                    m.typescript.as_str(),
                    m.kind,
                    m.endpoints.len(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("api_bones_test__Tools__LIMIT", "limit", L2Kind::Sync, 0),
                ("api_bones_test__Tools__clamp", "clamp", L2Kind::Sync, 0),
                ("api_bones_test__Tools__label", "label", L2Kind::Sync, 0),
            ]
        );
    }

    #[test]
    fn methods_are_sorted_spelled_and_given_every_endpoint_listing_them() {
        let spec = spec(&[
            ("s", "p.S/Z", &["zeta"]),
            ("s", "p.S/A", &["alpha_beta", "zeta"]),
            ("s", "p.S/Other", &["unrelated"]),
        ]);
        let document = build(CLIENT, &spec).expect("ok");
        assert_eq!(document.schema, SCHEMA);
        assert_eq!(document.crate_name, "test-l2");
        let exports: Vec<_> = document.methods.iter().map(|m| m.export.as_str()).collect();
        assert_eq!(
            exports,
            [
                "api_bones_test__ZClient__alpha_beta",
                "api_bones_test__ZClient__label",
                "api_bones_test__ZClient__zeta"
            ]
        );
        assert_eq!(document.methods[0].typescript, "alphaBeta");
        assert_eq!(document.methods[0].endpoints, ["p.S/A"]);
        assert_eq!(document.methods[1].kind, L2Kind::Sync);
        assert_eq!(document.methods[1].endpoints.len(), 0);
        assert_eq!(document.methods[2].endpoints, ["p.S/A", "p.S/Z"]);
    }

    #[test]
    fn each_method_carries_its_type_rust_name_surface_and_kind() {
        let spec = spec(&[
            ("s", "p.S/One", &["fetch_one"]),
            ("s", "p.S/Watch", &["watch_all"]),
        ]);
        let document = build(TWO_TYPES, &spec).expect("ok");
        let [one, watch] = document.methods.as_slice() else {
            panic!("two methods: {:?}", document.methods);
        };
        assert_eq!(one.export, "api_bones_test__AClient__fetch_one");
        assert_eq!(one.ty, "AClient");
        assert_eq!(one.rust, "fetch_one");
        assert_eq!(one.typescript, "fetchOne");
        assert_eq!(one.surface, "s");
        assert_eq!(one.kind, L2Kind::Unary);
        assert_eq!(one.endpoints, ["p.S/One"]);
        assert_eq!(watch.export, "api_bones_test__BClient__watch_all");
        assert_eq!(watch.ty, "BClient");
        assert_eq!(watch.rust, "watch_all");
        assert_eq!(watch.typescript, "watchAll");
        assert_eq!(watch.surface, "s");
        assert_eq!(watch.kind, L2Kind::Stream);
        assert_eq!(watch.endpoints, ["p.S/Watch"]);
    }

    #[test]
    fn a_handle_export_is_its_handle_kind_and_a_result_export_is_unary() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export] fn a(&self) -> ListCall<generated::p::v1::R> { body() }
                #[export] fn b(&self) -> Batch<generated::p::v1::R> { body() }
                #[export] async fn c(&self) -> Stream<generated::p::v1::R> { body() }
                #[export] async fn d(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
        "#;
        let spec = spec(&[("s", "p.S/X", &["a", "b", "c", "d"])]);
        let kinds: Vec<_> = build(source, &spec)
            .expect("ok")
            .methods
            .iter()
            .map(|m| (m.rust.clone(), m.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("a".to_owned(), L2Kind::List),
                ("b".to_owned(), L2Kind::Batch),
                ("c".to_owned(), L2Kind::Stream),
                ("d".to_owned(), L2Kind::Unary),
            ]
        );
    }

    #[test]
    fn the_document_round_trips_through_its_text() {
        let spec = spec(&[("s", "p.S/A", &["alpha_beta", "zeta"])]);
        let document = build(CLIENT, &spec).expect("ok");
        let text = document.to_json();
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\"crate\": \"test-l2\""));
        let first = text.find("\"export\"").expect("export");
        let keys: Vec<_> = [
            "export",
            "type",
            "rust",
            "typescript",
            "surface",
            "kind",
            "endpoints",
        ]
        .iter()
        .map(|key| text[first..].find(&format!("\"{key}\":")).expect("key"))
        .collect();
        assert!(keys.is_sorted(), "{keys:?}");
        assert_eq!(L2Methods::from_json(&text).expect("read"), document);
    }

    #[test]
    fn a_document_of_the_earlier_shape_is_refused_naming_the_missing_field() {
        let old = r#"{
            "schema": "api-bones.l2-methods/v1", "service": "s", "crate": "c", "package": "p",
            "methods": [{"export": "s__C__m", "typescript": "m", "endpoints": ["p.S/M"]}]
        }"#;
        let error = L2Methods::from_json(old).expect_err("refused");
        assert!(matches!(error, L2ReadError::Malformed(_)));
        assert!(
            error.to_string().contains("missing field `type`"),
            "{error}"
        );
    }

    #[test]
    fn a_sync_method_with_no_endpoints_is_read() {
        let text = r#"{
            "schema": "api-bones.l2-methods/v1", "service": "s", "crate": "c", "package": "p",
            "methods": [{"export": "s__C__label", "type": "C", "rust": "label",
                "typescript": "label", "surface": "s", "kind": "sync", "endpoints": []}]
        }"#;
        let document = L2Methods::from_json(text).expect("read");
        assert_eq!(document.methods[0].kind, L2Kind::Sync);
        assert_eq!(document.methods[0].endpoints, Vec::<String>::new());
        assert!(document.to_json().contains("\"kind\": \"sync\""));
    }

    #[test]
    fn a_complete_document_of_another_schema_is_refused() {
        let spec = spec(&[("s", "p.S/A", &["alpha_beta", "zeta"])]);
        let mut document = build(CLIENT, &spec).expect("ok");
        document.schema = "api-bones.l2-methods/v0".to_owned();
        let error = L2Methods::from_json(&document.to_json()).expect_err("refused");
        assert_eq!(
            error,
            L2ReadError::Schema("api-bones.l2-methods/v0".to_owned())
        );
        assert!(
            error
                .to_string()
                .contains("expected `api-bones.l2-methods/v1`")
        );
    }

    #[test]
    fn a_document_missing_any_field_of_a_method_is_refused() {
        let spec = spec(&[("s", "p.S/A", &["alpha_beta", "zeta"])]);
        let text = build(CLIENT, &spec).expect("ok").to_json();
        for field in ["type", "rust", "surface", "kind"] {
            let mut value: serde_json::Value = serde_json::from_str(&text).expect("json");
            value["methods"][0]
                .as_object_mut()
                .expect("object")
                .remove(field);
            let error = L2Methods::from_json(&value.to_string()).expect_err("refused");
            assert!(
                error
                    .to_string()
                    .contains(&format!("missing field `{field}`")),
                "{field}: {error}"
            );
        }
    }

    #[test]
    fn an_unlisted_surface_is_refused_even_for_a_sync_export() {
        let source = r#"
            #[client(surface = "missing")]
            impl C { #[export(sync)] fn label(&self) -> String { body() } }
        "#;
        let error = build(source, &spec(&[])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::UnknownSurface {
                method: "label".to_owned(),
                surface: "missing".to_owned()
            }
        );
        assert!(error.to_string().contains("does not list"));
    }

    #[test]
    fn a_method_the_spec_does_not_list_is_refused() {
        let error = build(CLIENT, &spec(&[("s", "p.S/A", &["alpha_beta"])])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::NoEndpoint {
                method: "zeta".to_owned()
            }
        );
        assert!(error.to_string().contains("no `l2_methods` entry"));
    }

    #[test]
    fn a_local_export_serves_no_endpoint_and_keeps_its_call_kind() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export(local)] async fn read(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
        "#;
        let document = build(source, &spec(&[("s", "p.S/A", &["other"])])).expect("built");
        let read = &document.methods[0];
        assert_eq!(read.endpoints, [] as [String; 0]);
        assert_eq!(read.kind, L2Kind::Unary);
    }

    #[test]
    fn a_local_export_an_entry_lists_is_refused() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export(local)] async fn read(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
        "#;
        let error = build(source, &spec(&[("s", "p.S/A", &["read"])])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::LocalListed {
                method: "read".to_owned()
            }
        );
        assert!(error.to_string().contains("serves no endpoint"));
    }

    #[test]
    fn an_endpoint_listed_on_another_surface_is_not_found() {
        let error =
            build(CLIENT, &spec(&[("t", "p.S/A", &["alpha_beta", "zeta"])])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::NoEndpoint {
                method: "zeta".to_owned()
            }
        );
    }

    #[test]
    fn an_export_of_a_surface_the_package_is_not_a_target_of_is_left_out() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export] async fn fetch(&self) -> Result<generated::p::v1::R, Error> { body() }
                #[export(surface = "t")] async fn only_here(&self) -> Result<generated::p::v1::R, Error> { body() }
                #[export(sync, surface = "t")] fn label() -> String { body() }
            }
        "#;
        let mut spec = spec(&[("s", "p.S/A", &["fetch"])]);
        spec.unlisted.insert("t".to_owned());
        let document = build(source, &spec).expect("unlisted exports need no endpoint");
        let rust: Vec<&str> = document.methods.iter().map(|m| m.rust.as_str()).collect();
        assert_eq!(rust, ["fetch"]);
        assert_eq!(document.methods[0].surface, "s");
    }

    #[test]
    fn an_unlisted_surface_must_still_be_a_surface_of_the_spec() {
        let source = r#"
            #[client(surface = "missing")]
            impl C { #[export(sync)] fn label(&self) -> String { body() } }
        "#;
        let mut spec = spec(&[]);
        spec.unlisted.insert("t".to_owned());
        assert!(matches!(
            build(source, &spec),
            Err(L2Error::UnknownSurface { .. })
        ));
    }

    #[test]
    fn scope_drops_unlisted_exports_and_a_client_left_with_none() {
        let source = &format!(
            "{KEPT_HEAD}{}",
            r#"
            }
            #[client(surface = "t")]
            impl Gone {
                #[export(sync)] fn label(&self) -> String { body() }
            }
            #[client(surface = "t")]
            impl Bare {}
        "#
        );
        let model = Model::from_source(source).expect("a model");
        let mut spec = spec(&[]);
        assert_eq!(spec.scope(&model), model, "nothing is unlisted");
        spec.unlisted.insert("t".to_owned());
        let scoped = spec.scope(&model);
        let view: Vec<(&str, Vec<&str>)> = scoped
            .clients
            .iter()
            .map(|c| {
                (
                    c.ty.as_str(),
                    c.exports.iter().map(|e| e.method.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(view, [("Kept", vec!["fetch"]), ("Bare", vec![])]);
        assert!(spec.lists("s") && !spec.lists("t"));
    }

    #[test]
    fn scope_keeps_a_credential_object_only_when_a_carried_export_reaches_it() {
        let source = r#"
            #[client(object, credential)]
            pub struct Returned;
            #[client(object, credential)]
            pub struct Accepted;
            #[client(object, credential)]
            pub struct Owning;
            #[client(object, credential)]
            pub struct Unreached;
            #[client(object, credential)]
            pub struct Unused;
            #[client(object, surface = "s")]
            impl Owning {
                #[export(sync)] fn label(&self) -> String { body() }
            }
            #[client(object, surface = "t")]
            impl Unreached {
                #[export(sync)] fn label(&self) -> String { body() }
            }
            #[client(object, surface = "s")]
            impl Unused {}
            #[client(surface = "s")]
            impl Kept {
                #[export(sync)] fn open(&self) -> Returned { body() }
                #[export(sync)] fn take(&self, held: &Accepted) -> String { body() }
                #[export(sync, surface = "t")] fn other(&self) -> Unreached { body() }
                #[export(sync, surface = "t")] fn give(&self, held: &Unreached) -> String { body() }
            }
        "#;
        let model = Model::from_source(source).expect("a model");
        let mut spec = spec(&[]);
        spec.unlisted.insert("t".to_owned());
        let scoped = spec.scope(&model);
        assert_eq!(
            scoped.credential_objects,
            ["Returned", "Accepted", "Owning"]
        );
        assert_eq!(scoped.objects, ["Returned", "Accepted", "Owning"]);
        let clients: Vec<&str> = scoped.clients.iter().map(|c| c.ty.as_str()).collect();
        assert_eq!(clients, ["Owning", "Kept"]);
        spec.unlisted.clear();
        assert_eq!(
            spec.scope(&model).credential_objects,
            ["Returned", "Accepted", "Owning", "Unreached"]
        );
    }

    #[test]
    fn scope_drops_an_object_whose_client_it_drops() {
        let source = r#"
            #[client(object)]
            pub struct Bare;
            #[client(object)]
            pub struct Returned;
            #[client(object)]
            pub struct Dropped;
            #[client(object, surface = "t")]
            impl Returned {
                #[export(sync)] fn label(&self) -> String { body() }
            }
            #[client(object, surface = "t")]
            impl Dropped {
                #[export(sync)] fn label(&self) -> String { body() }
            }
            #[client(surface = "s")]
            impl Kept {
                #[export(sync)] fn open(&self) -> Returned { body() }
                #[export(sync, surface = "t")] fn watch(&self) -> Dropped { body() }
            }
        "#;
        let model = Model::from_source(source).expect("a model");
        let mut spec = spec(&[]);
        spec.unlisted.insert("t".to_owned());
        assert_eq!(spec.scope(&model).objects, ["Bare", "Returned"]);
        spec.unlisted.clear();
        assert_eq!(spec.scope(&model).objects, ["Bare", "Returned", "Dropped"]);
    }

    #[test]
    fn a_package_carrying_some_surfaces_leaves_the_others_unlisted() {
        let source = &format!(
            "{KEPT_HEAD}{}",
            r#"
                #[export(sync, surface = "u")] fn label(&self) -> String { body() }
            }
        "#
        );
        let model = Model::from_source(source).expect("a model");
        let only_s = SpecL2Methods::carrying(&model, ["s"]);
        assert_eq!(
            only_s.unlisted,
            BTreeSet::from(["t".to_owned(), "u".to_owned()])
        );
        assert!(only_s.lists("s") && !only_s.lists("t") && !only_s.lists("u"));
        let scoped = only_s.scope(&model);
        assert_eq!(scoped.clients[0].exports.len(), 1);
        let all = SpecL2Methods::carrying(&model, ["s", "t", "u"]);
        assert!(all.unlisted.is_empty());
        assert_eq!(all.scope(&model), model);
        let none = SpecL2Methods::carrying(&model, []);
        assert_eq!(none.scope(&model).clients.len(), 0);
    }

    #[test]
    fn a_name_with_a_double_underscore_is_refused() {
        let source = r#"
            #[client(surface = "s")]
            impl C { #[export] async fn a__b(&self) -> Result<generated::p::v1::R, Error> { body() } }
        "#;
        let error = build(source, &spec(&[("s", "p.S/A", &["a__b"])])).expect_err("refused");
        assert!(matches!(error, L2Error::Name(_)));
        assert!(error.to_string().contains("`__`"));
    }

    #[test]
    fn a_repeated_client_type_is_refused() {
        let twice = r#"
            #[client(surface = "s")]
            impl C { #[export] async fn go(&self) -> Result<generated::p::v1::R, Error> { body() } }
            #[client(surface = "t")]
            impl C { #[export] async fn go(&self) -> Result<generated::p::v1::R, Error> { body() } }
        "#;
        let spec_go = spec(&[("s", "p.S/A", &["go"]), ("t", "p.S/A", &["go"])]);
        let error = build(twice, &spec_go).expect_err("refused");
        assert_eq!(
            error,
            L2Error::DuplicateExport {
                export: "api_bones_test__C__go".to_owned()
            }
        );
        assert!(error.to_string().contains("defined twice"));
    }

    #[test]
    fn a_spelling_repeated_within_one_type_is_refused() {
        let spelled = r#"
            #[client(surface = "s")]
            impl C {
                #[export] async fn a_b(&self) -> Result<generated::p::v1::R, Error> { body() }
                #[export] async fn a_B(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
        "#;
        let error = build(spelled, &spec(&[("s", "p.S/A", &["a_b", "a_B"])])).expect_err("refused");
        assert_eq!(
            error,
            L2Error::DuplicateTypescript {
                ty: "C".to_owned(),
                typescript: "aB".to_owned()
            }
        );
        assert!(error.to_string().contains("two exports of `C`"));
    }

    const SHARED_NAME: &str = r#"
        #[client(surface = "s")]
        impl C { #[export] async fn authorize(&self) -> Result<generated::p::v1::R, Error> { body() } }
        #[client(surface = "t")]
        impl D { #[export] async fn authorize(&self) -> Result<generated::p::v1::R, Error> { body() } }
    "#;

    #[test]
    fn one_method_name_on_two_types_of_different_surfaces_resolves_per_surface() {
        let spec = spec(&[
            ("s", "p.Device/Authorize", &["authorize"]),
            ("t", "p.Flow/Authorize", &["authorize"]),
        ]);
        let document = build(SHARED_NAME, &spec).expect("ok");
        let [c, d] = document.methods.as_slice() else {
            panic!("two methods: {:?}", document.methods);
        };
        assert_eq!((c.ty.as_str(), c.typescript.as_str()), ("C", "authorize"));
        assert_eq!(c.endpoints, ["p.Device/Authorize"]);
        assert_eq!((d.ty.as_str(), d.typescript.as_str()), ("D", "authorize"));
        assert_eq!(d.endpoints, ["p.Flow/Authorize"]);
    }

    #[test]
    fn qualified_names_resolve_per_type_of_one_surface() {
        let same_surface = SHARED_NAME.replace("\"t\"", "\"s\"");
        let spec = spec(&[
            ("s", "p.Device/Authorize", &["C.authorize"]),
            ("s", "p.Flow/Authorize", &["D.authorize"]),
        ]);
        let document = build(&same_surface, &spec).expect("ok");
        let [c, d] = document.methods.as_slice() else {
            panic!("two methods: {:?}", document.methods);
        };
        assert_eq!((c.ty.as_str(), c.rust.as_str()), ("C", "authorize"));
        assert_eq!(c.endpoints, ["p.Device/Authorize"]);
        assert_eq!((d.ty.as_str(), d.rust.as_str()), ("D", "authorize"));
        assert_eq!(d.endpoints, ["p.Flow/Authorize"]);
    }

    #[test]
    fn a_bare_name_two_types_of_one_surface_export_is_refused() {
        let same_surface = SHARED_NAME.replace("\"t\"", "\"s\"");
        let spec = spec(&[("s", "p.Device/Authorize", &["authorize"])]);
        let error = build(&same_surface, &spec).expect_err("refused");
        assert_eq!(
            error,
            L2Error::AmbiguousMethod {
                surface: "s".to_owned(),
                method: "authorize".to_owned(),
                types: vec!["C".to_owned(), "D".to_owned()],
            }
        );
        assert!(
            error
                .to_string()
                .contains("write `Type.method` (`C.authorize`, `D.authorize`)")
        );
    }

    #[test]
    fn one_sync_or_local_name_on_two_types_of_one_surface_is_accepted() {
        let source = r#"
            #[client(surface = "s")]
            impl C {
                #[export(sync)] fn ready(&self) -> bool { body() }
                #[export(local)] async fn admit(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
            #[client(surface = "s")]
            impl D {
                #[export(sync)] fn ready(&self) -> bool { body() }
                #[export(local)] async fn admit(&self) -> Result<generated::p::v1::R, Error> { body() }
            }
        "#;
        let document = build(source, &spec(&[])).expect("ok");
        let named: Vec<(&str, &str)> = document
            .methods
            .iter()
            .map(|m| (m.ty.as_str(), m.rust.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("C", "admit"),
                ("C", "ready"),
                ("D", "admit"),
                ("D", "ready")
            ]
        );
        assert!(document.methods.iter().all(|m| m.endpoints.is_empty()));
    }

    #[test]
    fn scope_drops_a_host_interface_no_carried_export_takes() {
        let model = Model::from_source(
            r#"
            #[client(host, proto = pb)]
            pub trait Claims { #[export(sync)] fn claim(&self, id: &str) -> bool; }
            #[client(surface = "kept", proto = pb)]
            impl C {
                #[export(sync)]
                pub fn label(&self) -> bool { body() }
                #[export(sync, surface = "hosted")]
                pub fn take(&self, claims: &dyn Claims) -> bool { body() }
            }
            "#,
        )
        .expect("model");
        let mut spec = spec(&[]);
        assert_eq!(spec.scope(&model).hosts, model.hosts);
        spec.unlisted.insert("hosted".to_owned());
        assert_eq!(
            spec.scope(&model).hosts,
            Vec::<crate::model::HostInterface>::new()
        );
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! What every `lane <language>` generator shares: the `l2-methods.json` it
//! reads, the check that the crate and that document export the same methods,
//! the header of the file, and writing the file or, under `--check`, proving it
//! is what would be written.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail, ensure};
use api_bones_sdk_gen::wrapper_common::{Contract, crate_license};
use api_bones_sdk_model::{
    Client, Export, HandleKind, Model, Return, Shape, SpecL2Methods, export_name,
};

use crate::native_tests::members::{Cell, Members};

/// The facets of the object members file a lane lowers an object op with: the
/// export that makes an object (`open_view`), a sync method, an async method,
/// a stream method, a method that returns a sub-object, an export that takes
/// objects, the release and the collection of objects.
const OBJECT_FACETS: [&str; 9] = [
    "open_view",
    "sync_method",
    "async_method",
    "stream_method",
    "stream_pass",
    "sub_object",
    "pass",
    "release",
    "collect",
];

/// The most differing lines `--check` prints.
const SHOWN_DIFFERENCES: usize = 20;

/// The arguments every `lane <language>` takes.
#[derive(clap::Args)]
pub(crate) struct LaneArgs {
    /// Directory of a Layer 2 crate (holds Cargo.toml and src/); `lane
    /// typescript` takes it once for each wrapper package it drives
    #[arg(long = "crate", required = true)]
    pub(crate) krate: Vec<PathBuf>,
    /// The `l2-methods.json` of the wrapper of the `--crate` at the same
    /// position: its `package` is the wrapper the program drives and its
    /// exports are ones it must call
    #[arg(long, required = true)]
    pub(crate) methods: Vec<PathBuf>,
    /// Directory of the lane crate that loads the program; its Cargo.toml
    /// `license` is the license the Kotlin file states, while the TypeScript
    /// file is MIT
    #[arg(long)]
    pub(crate) lane_crate: PathBuf,
    /// The file to write
    #[arg(long)]
    pub(crate) out: PathBuf,
    /// Write nothing; fail with the differing lines when `--out` is not what
    /// would be written
    #[arg(long)]
    pub(crate) check: bool,
    /// The members file of the object surfaces: a crate with object types
    /// lowers an object op only for a facet this file locks for the lane's
    /// target; any other facet is `unsupported`, which fails the lane
    #[arg(long, default_value = "docs/sdkspec-sdk-object.members.toml")]
    pub(crate) object_members: PathBuf,
}

impl LaneArgs {
    /// The crate's model reduced to the surfaces the methods document lists,
    /// the methods document and the license the file states, of the one package
    /// the program drives.
    ///
    /// # Errors
    ///
    /// More than one `--crate` or `--methods`, and an input that cannot be read.
    pub(crate) fn load(&self) -> anyhow::Result<(Model, Methods, String)> {
        ensure!(
            self.krate.len() == 1 && self.methods.len() == 1,
            "this lane drives one package: give one --crate and one --methods"
        );
        let (model, methods) = self
            .load_scoped(Methods::scope)?
            .pop()
            .context("no package is given")?;
        Ok((model, methods, crate_license(&self.lane_crate)?))
    }

    /// The model and methods document of each package the program drives, in
    /// the order given, with the `test_only` exports of the listed surfaces
    /// kept, for a lane that drives the test-only entry of its wrappers.
    ///
    /// # Errors
    ///
    /// A count of `--crate` that is not the count of `--methods`, and an input
    /// that cannot be read, the lane crate's manifest among them.
    pub(crate) fn load_test_only(&self) -> anyhow::Result<Vec<(Model, Methods)>> {
        let packages = self.load_scoped(Methods::scope_test_only)?;
        crate_license(&self.lane_crate)?;
        Ok(packages)
    }

    fn load_scoped(
        &self,
        scope: fn(&Methods, &Model) -> anyhow::Result<Model>,
    ) -> anyhow::Result<Vec<(Model, Methods)>> {
        ensure!(
            self.krate.len() == self.methods.len(),
            "give one --methods for each --crate"
        );
        self.krate
            .iter()
            .zip(&self.methods)
            .map(|(krate, document)| {
                let methods = read_methods(document)?;
                let model = scope(&methods, &api_bones_sdk_gen::features::read_model(krate)?)?;
                Ok((model, methods))
            })
            .collect()
    }

    /// The object facets the members file locks for `target`. A crate with no
    /// object type needs no file; a crate with one fails on a file it cannot
    /// read.
    pub(crate) fn object_rows(&self, model: &Model, target: &str) -> anyhow::Result<ObjectRows> {
        if model.objects.is_empty() {
            return Ok(ObjectRows::default());
        }
        Ok(ObjectRows::of(
            &Members::load(&self.object_members)?,
            target,
        ))
    }

    /// Writes `text` to `--out`, or under `--check` proves it is there; a
    /// failed check leaves the expected text under `target/sdk-lane/<lane>`.
    pub(crate) fn write(&self, lane: &str, text: &str) -> anyhow::Result<()> {
        let kept = Path::new("target/sdk-lane").join(lane);
        write_or_check(&self.out, self.check, lane, text, &kept)
    }
}

/// What a dispatch needs of the wrapper's `l2-methods.json`.
pub(crate) struct Methods {
    pub(crate) service: String,
    /// The wrapper package the program drives.
    pub(crate) package: String,
    /// The exports, in the document's order, each with the `sdk_surfaces`
    /// surface that names it.
    pub(crate) exports: Vec<(String, String)>,
}

impl Methods {
    /// `model` reduced to the surfaces this document lists: a wrapper leaves
    /// the exports of a surface it is no target of out of its document, so the
    /// crate side of the comparison with the document leaves them out too.
    ///
    /// # Errors
    ///
    /// A document that lists no export: no surface is carried, so a dispatch
    /// built from it would call nothing and pass.
    pub(crate) fn scope(&self, model: &Model) -> anyhow::Result<Model> {
        Ok(self.carried(model)?.scope(model))
    }

    /// [`Self::scope`] with the `test_only` exports of the listed surfaces
    /// kept. The document lists none of them, so a surface is known to it only
    /// by a published export.
    ///
    /// # Errors
    ///
    /// As [`Self::scope`], and a `test_only` export on a surface with no
    /// published export: its dispatch would carry no arm for it.
    pub(crate) fn scope_test_only(&self, model: &Model) -> anyhow::Result<Model> {
        let carried = self.carried(model)?;
        let unarmed = model
            .clients
            .iter()
            .flat_map(|client| &client.exports)
            .find(|export| export.gate.is_some() && !carried.lists(&export.surface));
        if let Some(export) = unarmed {
            bail!(
                "the test_only export `{}` is on the surface `{}`, which has no published export in the l2-methods.json of `{}`, so the dispatch would carry no arm for it",
                export.method,
                export.surface,
                self.package
            );
        }
        Ok(carried.scope_test_only(model))
    }

    fn carried(&self, model: &Model) -> anyhow::Result<SpecL2Methods> {
        ensure!(
            !self.exports.is_empty(),
            "the l2-methods.json of `{}` lists no export, so no surface is carried",
            self.package
        );
        let surfaces = self.exports.iter().map(|(_, surface)| surface.as_str());
        Ok(SpecL2Methods::carrying(model, surfaces))
    }
}

/// The service, package and exports (with their surfaces) of the
/// document at `path`.
pub(crate) fn read_methods(path: &Path) -> anyhow::Result<Methods> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let document: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("{} is not JSON", path.display()))?;
    let field = |value: &serde_json::Value, key: &str| -> anyhow::Result<String> {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("{} has no string `{key}`", path.display()))
    };
    let exports = document
        .get("methods")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow!("{} has no `methods` list", path.display()))?
        .iter()
        .map(|method| Ok((field(method, "export")?, field(method, "surface")?)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(Methods {
        service: field(&document, "service")?,
        package: field(&document, "package")?,
        exports,
    })
}

/// Refuses a crate whose exports are not the document's: a dispatch built
/// from either would call an export that is gone or miss one that was added.
/// A synchronous method is an entry of the document like any other export; a
/// `test_only` one is in no published document.
pub(crate) fn same_exports(model: &Model, methods: &Methods) -> anyhow::Result<()> {
    let mut crate_side = BTreeSet::new();
    for client in &model.clients {
        for export in client
            .exports
            .iter()
            .filter(|e| e.gate.is_none() && !model.is_bin(&client.ty, &e.method))
        {
            crate_side.insert(export_name(&methods.service, &client.ty, &export.method)?);
        }
    }
    for constructor in &model.constructors {
        crate_side.insert(export_name(
            &methods.service,
            &constructor.target,
            &constructor.method,
        )?);
    }
    let listed: BTreeSet<String> = methods
        .exports
        .iter()
        .map(|(export, _)| export.clone())
        .collect();
    let only_crate: Vec<_> = crate_side.difference(&listed).collect();
    let only_listed: Vec<_> = listed.difference(&crate_side).collect();
    ensure!(
        only_crate.is_empty() && only_listed.is_empty(),
        "the crate and l2-methods.json export different methods: only the crate has {only_crate:?}, only l2-methods.json has {only_listed:?}"
    );
    Ok(())
}

/// The facet of the object members file that lowers `export` of `client`, or
/// `None` for an export that makes, takes and belongs to no object. An export
/// of a client that returns an object is `open_view`, one that takes objects
/// is `stream_pass` when it returns a stream and `pass` otherwise; a method of
/// an object is `stream_method` when it returns a stream, else `async_method`
/// when it is async,
/// `sub_object` when it returns an object, `sync_method` otherwise.
pub(crate) fn object_facet(client: &Client, export: &Export) -> Option<&'static str> {
    let makes = matches!(export.ret, Return::Object { .. });
    let takes = export.input.params().iter().any(|param| param.object);
    let streams = matches!(
        export.ret,
        Return::Handle {
            kind: HandleKind::Stream,
            ..
        }
    );
    match (client.object, makes, takes) {
        (false, false, false) => None,
        (false, true, _) => Some("open_view"),
        (false, false, true) if streams => Some("stream_pass"),
        (false, false, true) => Some("pass"),
        (true, ..) if streams => Some("stream_method"),
        (true, ..) if !export.sync => Some("async_method"),
        (true, true, _) => Some("sub_object"),
        (true, false, _) => Some("sync_method"),
    }
}

/// The object facets a members file locks for one target of a lane. A facet
/// with no locked row (a missing or an owed row) is absent: its object ops
/// render `unsupported`, which fails the lane, never a silent skip.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ObjectRows {
    /// Facet to the native member the row locks.
    locked: BTreeMap<&'static str, String>,
}

impl ObjectRows {
    /// The locked `object.<facet>` rows of `target`.
    pub(crate) fn of(members: &Members, target: &str) -> Self {
        let locked = OBJECT_FACETS
            .into_iter()
            .filter_map(
                |facet| match members.cell(target, &format!("object.{facet}")) {
                    Cell::Locked { member, .. } => Some((facet, member)),
                    Cell::Owed(_) | Cell::Missing => None,
                },
            )
            .collect();
        Self { locked }
    }

    /// Whether `facet` is locked.
    pub(crate) fn has(&self, facet: &str) -> bool {
        self.locked.contains_key(facet)
    }

    /// The facet `export` of `client` needs that is not locked, if any.
    pub(crate) fn missing(&self, client: &Client, export: &Export) -> Option<&'static str> {
        object_facet(client, export).filter(|facet| !self.has(facet))
    }

    /// The name of the method the locked `facet` row calls: the identifier
    /// before the first `(` of the member (`close()`, `view.free(): void`),
    /// after its last `.`. `None` when the facet is not locked or the member
    /// names no call.
    pub(crate) fn method(&self, facet: &str) -> Option<&str> {
        let head = self.locked.get(facet)?.split('(').next()?;
        let name = head.rsplit(['.', ' ']).next()?;
        (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
    }
}

/// The object type a parameter that crosses as an object names: the type
/// `&T` of the model, as the tokens print it, without the reference.
pub(crate) fn object_type(ty: &str) -> &str {
    ty.trim_start_matches('&').trim()
}

/// The `open` arms and the `call` arms of every client: `open` builds one
/// client with methods, `call` runs one export, and `sdk` builds the whole SDK
/// from the clients opened. An object type is never opened; its exports, and
/// the exports that make or take an object, have call arms like any other. An
/// export with a host interface parameter has one only where `carries_hosts`:
/// the dispatch of that lane implements the interface by asking its parent.
///
/// # Errors
///
/// A crate and a methods document that list different exports, and any error
/// of `open` or `call`.
pub(crate) fn client_arms(
    model: &Model,
    methods: &Methods,
    carries_hosts: bool,
    open: impl Fn(&Client) -> anyhow::Result<String>,
    call: impl Fn(&Client, &Export) -> anyhow::Result<String>,
    sdk: impl FnOnce(&[&Client]) -> String,
) -> anyhow::Result<(String, String)> {
    same_exports(model, methods)?;
    let (mut opens, mut calls, mut opened) = (String::new(), String::new(), Vec::new());
    for client in &model.clients {
        if !client.object
            && !client.module
            && client.exports.iter().any(|e| e.shape == Shape::Method)
        {
            opens.push_str(&open(client)?);
            opened.push(client);
        }
        for export in &client.exports {
            if model.is_bin(&client.ty, &export.method)
                || !carries_hosts && export.input.params().iter().any(|param| param.host)
            {
                continue;
            }
            calls.push_str(&call(client, export)?);
        }
    }
    opens.push_str(&sdk(&opened));
    Ok((opens, calls))
}

/// The arm of `call` that runs `export`, or, for an export whose object facet
/// the members file does not lock for the lane, the `unsupported` arm that
/// `refused` spells from the export's key and the missing facet.
///
/// # Errors
///
/// An export the contract cannot spell as a key, and the errors of `call`,
/// which runs the export with the arguments the arm of a lane gets.
pub(crate) fn gated_arm(
    contract: &Contract,
    service: &str,
    rows: &ObjectRows,
    client: &Client,
    export: &Export,
    refused: fn(&str, &str) -> String,
    call: impl FnOnce(&Contract, &str, &Client, &Export) -> anyhow::Result<String>,
) -> anyhow::Result<String> {
    match rows.missing(client, export) {
        Some(facet) => Ok(refused(
            &export_name(service, &client.ty, &export.method)?,
            facet,
        )),
        None => call(contract, service, client, export),
    }
}

/// The two comment lines every dispatch starts with: its license, and who wrote
/// it.
pub(crate) fn header(license: &str, lane: &str) -> String {
    format!(
        "// SPDX-License-Identifier: {license}\n// Generated by api-bones-sdk-gen lane {lane}; do not edit.\n"
    )
}

/// The exports as the entries of a list, one per line, each line indented by
/// `indent`. `entry` spells one export and its surface as a pair of the lane's
/// language.
pub(crate) fn listed(
    methods: &Methods,
    indent: &str,
    entry: impl Fn(&str, &str) -> String,
) -> String {
    let mut out = String::new();
    for (export, surface) in &methods.exports {
        let _ = writeln!(out, "{indent}{},", entry(export, surface));
    }
    out
}

/// Writes `text` to `out`, or with `check` proves `out` holds exactly `text`.
/// A failed check first writes `text` to `kept/<stem>.expected.<ext>` of `out`;
/// `out` itself is never written under `check`.
///
/// # Errors
///
/// A file that cannot be read or written, and under `check` a file that
/// differs, with the lines that do.
pub(crate) fn write_or_check(
    out: &Path,
    check: bool,
    lane: &str,
    text: &str,
    kept: &Path,
) -> anyhow::Result<()> {
    if check {
        let found = std::fs::read_to_string(out).ok();
        if found.as_deref() != Some(text) {
            let part = |p: Option<&std::ffi::OsStr>| {
                p.map_or_else(String::new, |s| s.to_string_lossy().into_owned())
            };
            let name = format!(
                "{}.expected.{}",
                part(out.file_stem()),
                part(out.extension())
            );
            write_or_check(&kept.join(name), false, lane, text, kept)?;
        }
        let found = found.with_context(|| format!("cannot read {}", out.display()))?;
        ensure!(
            found == text,
            "{} is out of date; run `api-bones-sdk-call-gen lane {lane}` to rewrite it\n{}",
            out.display(),
            differences(&found, text)
        );
        return Ok(());
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(out, text).with_context(|| format!("cannot write {}", out.display()))
}

/// The lines of `found` that differ from `expected`, at most
/// [`SHOWN_DIFFERENCES`] of them.
fn differences(found: &str, expected: &str) -> String {
    let found: Vec<&str> = found.lines().collect();
    let expected: Vec<&str> = expected.lines().collect();
    let mut out = String::new();
    let mut shown = 0;
    for at in 0..found.len().max(expected.len()) {
        let (have, want) = (found.get(at), expected.get(at));
        if have == want {
            continue;
        }
        if shown == SHOWN_DIFFERENCES {
            out.push_str("...\n");
            break;
        }
        let _ = writeln!(out, "line {}:", at + 1);
        if let Some(line) = have {
            let _ = writeln!(out, "- {line}");
        }
        if let Some(line) = want {
            let _ = writeln!(out, "+ {line}");
        }
        shown += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrapper_common::testkit::scratch;

    fn write(dir: &Path, name: &str, text: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("a file");
        path
    }

    #[test]
    fn the_methods_document_names_its_service_package_and_exports() {
        let dir = scratch("methods");
        let good = write(
            &dir,
            "good.json",
            r#"{"service":"svc","crate":"svc-l2","package":"p.q","methods":[{"export":"a","surface":"s"},{"export":"b","surface":"t"}]}"#,
        );
        let methods = read_methods(&good).expect("read");
        assert_eq!(
            (
                methods.service.as_str(),
                methods.package.as_str(),
                methods.exports
            ),
            (
                "svc",
                "p.q",
                vec![
                    ("a".to_owned(), "s".to_owned()),
                    ("b".to_owned(), "t".to_owned())
                ]
            )
        );
        for (name, text, says) in [
            ("missing.json", None, "cannot read"),
            ("text.json", Some("not json"), "is not JSON"),
            (
                "none.json",
                Some(r#"{"service":"s","crate":"c","package":"p"}"#),
                "no `methods` list",
            ),
            (
                "entry.json",
                Some(r#"{"service":"s","crate":"c","package":"p","methods":[{}]}"#),
                "no string `export`",
            ),
            (
                "surface.json",
                Some(r#"{"service":"s","crate":"c","package":"p","methods":[{"export":"a"}]}"#),
                "no string `surface`",
            ),
            (
                "service.json",
                Some(r#"{"crate":"c","package":"p","methods":[]}"#),
                "no string `service`",
            ),
            (
                "package.json",
                Some(r#"{"service":"s","crate":"c","methods":[]}"#),
                "no string `package`",
            ),
        ] {
            let path = match text {
                Some(text) => write(&dir, name, text),
                None => dir.join(name),
            };
            let refused = format!("{:#}", read_methods(&path).err().expect("refused"));
            assert!(refused.contains(says), "{name}: {refused}");
        }
    }

    const SURFACES: &str = r#"
        #[client(surface = "s", proto = pb)]
        impl WidgetsClient {
            #[export]
            pub async fn fetch(&self) -> Result<generated::p::v1::R, Error> { body() }
            #[export(sync, surface = "host")]
            pub fn draft(&self) -> String { body() }
        }

        #[client(surface = "host", proto = pb)]
        impl SessionClient {
            #[export]
            pub async fn open_session(&self) -> Result<String, Error> { body() }
        }
    "#;

    #[test]
    fn a_methods_document_scopes_the_crate_to_the_surfaces_it_lists() {
        let model = Model::from_source(SURFACES).expect("a model");
        let methods = |entries: &[(&str, &str)]| Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports: entries
                .iter()
                .map(|(export, surface)| ((*export).to_owned(), (*surface).to_owned()))
                .collect(),
        };
        let only_s = methods(&[("svc__WidgetsClient__fetch", "s")]);
        let scoped = only_s.scope(&model).expect("scoped");
        let carried: Vec<&str> = scoped.clients.iter().map(|c| c.ty.as_str()).collect();
        assert_eq!(carried, ["WidgetsClient"]);
        assert_eq!(
            scoped.clients[0].exports.len(),
            1,
            "the host draft is left out"
        );
        same_exports(&scoped, &only_s).expect("the scoped crate is the document");
        assert!(
            same_exports(&model, &only_s).is_err(),
            "the full crate has an export the document leaves out"
        );

        let both = methods(&[
            ("svc__WidgetsClient__fetch", "s"),
            ("svc__SessionClient__open_session", "host"),
        ]);
        assert_eq!(both.scope(&model).expect("scoped"), model);

        let refused = format!("{:#}", methods(&[]).scope(&model).expect_err("refused"));
        assert!(refused.contains("lists no export"), "{refused}");
    }

    #[test]
    fn a_constructor_is_an_export_of_the_crate_the_document_lists() {
        let model = Model::from_source(
            r#"
            #[client(surface = "s", shared)]
            impl SessionClient { #[export(sync)] pub fn ready(&self) -> bool { body() } }
            #[client(surface = "s")]
            impl AccessClient {
                #[export(sync)] pub fn label(&self) -> bool { body() }
                #[export(sync, constructor, ffi = false)]
                pub fn over_session(session: &SessionClient) -> Self { body() }
            }
            #[client(surface = "t")]
            impl PeerClient {
                #[export(sync)] pub fn name(&self) -> bool { body() }
            }
            "#,
        )
        .expect("a model");
        let methods = |entries: &[&str]| Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports: entries
                .iter()
                .map(|export| ((*export).to_owned(), "s".to_owned()))
                .collect(),
        };
        let listed = methods(&[
            "svc__SessionClient__ready",
            "svc__AccessClient__label",
            "svc__AccessClient__over_session",
        ]);
        let scoped = listed.scope(&model).expect("scoped");
        assert_eq!(scoped.constructors.len(), 1);
        same_exports(&scoped, &listed).expect("the constructor is listed");
        let without = methods(&["svc__SessionClient__ready", "svc__AccessClient__label"]);
        assert!(same_exports(&scoped, &without).is_err());
    }

    #[test]
    fn differing_lines_are_listed_and_a_long_list_is_cut() {
        assert_eq!(differences("a\nb\nc\n", "a\nx\nc\n"), "line 2:\n- b\n+ x\n");
        assert_eq!(differences("a\n", "a\nb\n"), "line 2:\n+ b\n");
        assert_eq!(differences("a\nb\n", "a\n"), "line 2:\n- b\n");
        let lines = |prefix: &str| {
            (0..30).fold(String::new(), |mut text, n| {
                writeln!(text, "{prefix}{n}").expect("a string");
                text
            })
        };
        let (long, other) = (lines(""), lines("x"));
        let shown = differences(&long, &other);
        assert_eq!(shown.matches("line ").count(), SHOWN_DIFFERENCES);
        assert!(shown.ends_with("...\n"));
    }

    #[test]
    fn a_test_only_export_on_a_surface_with_no_published_export_is_refused() {
        let model = Model::from_source(
            "#[client(surface = \"s\")] impl C { #[export(sync)] pub fn label(&self) -> String { body() } #[cfg(feature = \"seed\")] #[export(surface = \"t\", sync, test_only)] pub fn seed_state(&self) -> String { body() } }",
        )
        .expect("a model");
        let methods = |surfaces: &[&str]| Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports: surfaces
                .iter()
                .map(|surface| ((*surface).to_owned(), (*surface).to_owned()))
                .collect(),
        };
        let refused = methods(&["s"])
            .scope_test_only(&model)
            .expect_err("no arm")
            .to_string();
        assert!(
            refused.contains("`seed_state` is on the surface `t`"),
            "{refused}"
        );
        let kept = methods(&["s", "t"])
            .scope_test_only(&model)
            .expect("both surfaces");
        assert_eq!(kept.clients[0].exports.len(), 2);
    }

    #[test]
    fn the_header_and_the_export_list_are_the_fixed_lines_every_dispatch_starts_with() {
        assert_eq!(
            header("L", "x"),
            "// SPDX-License-Identifier: L\n// Generated by api-bones-sdk-gen lane x; do not edit.\n"
        );
        let methods = Methods {
            service: String::new(),
            package: String::new(),
            exports: vec![
                ("a".to_owned(), "s".to_owned()),
                ("b".to_owned(), "t".to_owned()),
            ],
        };
        assert_eq!(
            listed(&methods, "  ", |export, surface| format!(
                "{export}:{surface}"
            )),
            "  a:s,\n  b:t,\n"
        );
    }

    const OBJECTS: &str = r#"
        #[client(object)]
        pub struct WidgetView;

        #[client(object)]
        pub struct Label;

        #[client(surface = "s", proto = pb)]
        impl WidgetsClient {
            #[export(sync)]
            pub fn live_views(&self) -> u32 { 0 }
            #[export]
            pub async fn open_view(&self, id: String) -> Result<WidgetView, Error> { body() }
            #[export(sync)]
            pub fn same_widget(&self, a: &WidgetView, b: &WidgetView) -> bool { true }
            #[export(sync)]
            pub fn is_open(&self, a: &WidgetView, kind: String) -> bool { true }
            #[export(sync)]
            pub fn first_label(&self) -> Label { body() }
            #[export]
            pub async fn watch_view(&self, view: &WidgetView) -> Stream<pb::Tick> { body() }
        }

        #[client(object, surface = "s", proto = pb)]
        impl WidgetView {
            #[export(sync)]
            pub fn name(&self) -> String { body() }
            #[export(sync)]
            pub fn label(&self) -> Label { body() }
        }

        #[client(object, surface = "s")]
        impl Label {
            #[export(sync)]
            pub fn text(&self) -> String { body() }
        }
    "#;

    #[test]
    fn an_object_type_is_never_opened_but_every_export_that_makes_takes_or_belongs_to_one_has_a_call_arm()
     {
        let model = Model::from_source(OBJECTS).expect("a model");
        let exports = model
            .clients
            .iter()
            .flat_map(|client| {
                client
                    .exports
                    .iter()
                    .map(|e| export_name("svc", &client.ty, &e.method).expect("a name"))
            })
            .map(|export| (export, "s".to_owned()))
            .collect();
        let methods = Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports,
        };
        let opened = std::cell::RefCell::new(Vec::new());
        let (opens, calls) = client_arms(
            &model,
            &methods,
            false,
            |client| {
                opened.borrow_mut().push(client.ty.clone());
                Ok(format!("open {};", client.ty))
            },
            |client, export| Ok(format!("call {}.{};", client.ty, export.method)),
            |clients| format!("sdk {};", clients.len()),
        )
        .expect("arms");
        assert_eq!(opened.into_inner(), ["WidgetsClient"]);
        assert_eq!(opens, "open WidgetsClient;sdk 1;");
        assert_eq!(
            calls,
            "call WidgetsClient.live_views;call WidgetsClient.open_view;\
             call WidgetsClient.same_widget;call WidgetsClient.is_open;\
             call WidgetsClient.first_label;call WidgetsClient.watch_view;\
             call WidgetView.name;\
             call WidgetView.label;call Label.text;",
            "{calls}"
        );
    }

    #[test]
    fn an_export_that_takes_a_host_interface_has_a_call_arm_only_where_hosts_are_carried() {
        let model = Model::from_source(
            r#"
            #[client(host, proto = pb)]
            pub trait Claims { #[export(sync)] fn claim(&self, id: &str) -> bool; }
            #[client(surface = "s", proto = pb)]
            impl C {
                #[export(sync)]
                pub fn label(&self) -> bool { body() }
                #[export(sync)]
                pub fn take(&self, claims: &dyn Claims) -> bool { body() }
            }
            "#,
        )
        .expect("a model");
        let methods = Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports: ["label", "take"]
                .map(|method| {
                    let name = export_name("svc", "C", method).expect("a name");
                    (name, "s".to_owned())
                })
                .to_vec(),
        };
        let calls = |carries_hosts| {
            client_arms(
                &model,
                &methods,
                carries_hosts,
                |_| Ok(String::new()),
                |client, export| Ok(format!("call {}.{};", client.ty, export.method)),
                |_| String::new(),
            )
            .expect("arms")
            .1
        };
        assert_eq!(calls(false), "call C.label;");
        assert_eq!(calls(true), "call C.label;call C.take;");
    }

    #[test]
    fn the_function_of_a_bin_is_listed_by_neither_side_and_has_no_arm() {
        let model = Model::from_source(
            r#"
            #[client(surface = "s", proto = pb)]
            pub mod tools {
                #[export(sync)]
                pub fn label() -> bool { body() }
                #[export(bin = "do-it")]
                pub async fn run_it(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
            }
            "#,
        )
        .expect("a model");
        let label = export_name("svc", "tools", "label").expect("a name");
        let methods = Methods {
            service: "svc".to_owned(),
            package: "p.q".to_owned(),
            exports: vec![(label, "s".to_owned())],
        };
        let (_, calls) = client_arms(
            &model,
            &methods,
            true,
            |_| Ok(String::new()),
            |client, export| Ok(format!("call {}.{};", client.ty, export.method)),
            |_| String::new(),
        )
        .expect("arms");
        assert_eq!(calls, "call tools.label;");
    }

    fn facet_of(client: &str, method: &str) -> Option<&'static str> {
        let model = Model::from_source(&format!(
            "{OBJECTS}\n#[client(object)]\npub struct Plain;\n#[client(object, surface = \"s\", proto = pb)]\nimpl Plain {{\n#[export]\npub async fn reload(&self) -> Result<WidgetView, Error> {{ body() }}\n#[export(sync)]\npub fn kind_is(&self, k: String) -> bool {{ true }}\n#[export]\npub async fn watch(&self) -> Stream<pb::Tick> {{ body() }}\n}}\n"
        ))
        .expect("a model");
        let client = model
            .clients
            .iter()
            .find(|c| c.ty == client)
            .expect("a client");
        let export = client
            .exports
            .iter()
            .find(|e| e.method == method)
            .expect("an export");
        object_facet(client, export)
    }

    #[test]
    fn an_export_is_lowered_by_the_facet_that_says_what_it_does_with_objects() {
        for (client, method, facet) in [
            ("WidgetsClient", "live_views", None),
            ("WidgetsClient", "open_view", Some("open_view")),
            ("WidgetsClient", "same_widget", Some("pass")),
            ("WidgetsClient", "is_open", Some("pass")),
            ("WidgetsClient", "first_label", Some("open_view")),
            ("WidgetsClient", "watch_view", Some("stream_pass")),
            ("WidgetView", "name", Some("sync_method")),
            ("WidgetView", "label", Some("sub_object")),
            ("Label", "text", Some("sync_method")),
            ("Plain", "reload", Some("async_method")),
            ("Plain", "kind_is", Some("sync_method")),
            ("Plain", "watch", Some("stream_method")),
        ] {
            assert_eq!(facet_of(client, method), facet, "{client}.{method}");
        }
    }

    const OBJECT_MEMBERS: &str = r#"
schema = "bones.sdk.members.v1"
surface = "sdk-object"
targets = ["typescript", "kotlin"]

[typescript."object.open_view"]
member = "await sdk.widgetsClient.openView(id)"
sig = "x"
src = "C1"

[typescript."object.stream_method"]
member = "view.watch(ticks)"
sig = "x"
src = "C1"

[typescript."object.release"]
member = "view.free(): void"
sig = "x"
src = "C1"

[typescript."object.collect"]
member = "FinalizationRegistry"
sig = "x"
src = "C1"

[typescript."object.pass"]
owed = "A1"
issue = 7
proposed = "p"
gap = "g"

[kotlin."object.release"]
member = "close()"
sig = "x"
src = "C1"
"#;

    #[test]
    fn only_a_locked_row_of_the_target_lowers_a_facet_and_any_other_is_missing() {
        let members = Members::parse(OBJECT_MEMBERS).expect("members");
        let ts = ObjectRows::of(&members, "typescript");
        let kt = ObjectRows::of(&members, "kotlin");
        assert!(ts.has("open_view") && ts.has("release") && ts.has("collect"));
        assert!(ts.has("stream_method") && !kt.has("stream_method"));
        // An owed row, an absent row and a target without the row lock nothing.
        assert!(!ts.has("pass") && !ts.has("sync_method"));
        assert!(!kt.has("open_view") && kt.has("release"));
        assert!(!ObjectRows::of(&members, "swift").has("release"));
        assert!(!ObjectRows::default().has("release"));

        let model = Model::from_source(OBJECTS).expect("a model");
        let widgets = &model.clients[0];
        let find = |name: &str| widgets.exports.iter().find(|e| e.method == name).unwrap();
        assert_eq!(ts.missing(widgets, find("open_view")), None);
        assert_eq!(ts.missing(widgets, find("same_widget")), Some("pass"));
        assert_eq!(ts.missing(widgets, find("live_views")), None);
        assert_eq!(kt.missing(widgets, find("open_view")), Some("open_view"));
    }

    #[test]
    fn the_release_method_is_the_name_the_locked_row_calls() {
        let members = Members::parse(OBJECT_MEMBERS).expect("members");
        assert_eq!(
            ObjectRows::of(&members, "typescript").method("release"),
            Some("free")
        );
        assert_eq!(
            ObjectRows::of(&members, "kotlin").method("release"),
            Some("close")
        );
        assert_eq!(
            ObjectRows::of(&members, "typescript").method("open_view"),
            Some("openView")
        );
        // A row that is not locked, and a member that names no call.
        assert_eq!(ObjectRows::of(&members, "kotlin").method("pass"), None);
        assert_eq!(
            ObjectRows::of(&members, "typescript").method("collect"),
            Some("FinalizationRegistry")
        );
        let odd = ObjectRows {
            locked: BTreeMap::from([("release", "()".to_owned())]),
        };
        assert_eq!(odd.method("release"), None);
    }

    #[test]
    fn an_object_parameter_names_its_type_without_the_reference() {
        assert_eq!(object_type("& WidgetView"), "WidgetView");
        assert_eq!(object_type("&WidgetView"), "WidgetView");
        assert_eq!(object_type("WidgetView"), "WidgetView");
    }

    #[test]
    fn the_file_written_is_the_file_checked_and_a_stale_or_absent_one_fails() {
        let dir = scratch("write-or-check");
        let out = dir.join("nested/Dispatch.x");
        write_or_check(&out, false, "x", "one\ntwo\n", &dir).expect("written");
        assert_eq!(std::fs::read_to_string(&out).expect("a file"), "one\ntwo\n");
        write_or_check(&out, true, "x", "one\ntwo\n", &dir).expect("current");
        let stale = format!(
            "{:#}",
            write_or_check(&out, true, "x", "one\nthree\n", &dir).expect_err("stale")
        );
        assert!(stale.contains("is out of date; run `api-bones-sdk-call-gen lane x`"));
        assert!(
            stale.contains("- two") && stale.contains("+ three"),
            "{stale}"
        );
        assert_eq!(std::fs::read_to_string(&out).expect("kept"), "one\ntwo\n");
        let absent = format!(
            "{:#}",
            write_or_check(
                &dir.join("absent.x"),
                true,
                "x",
                "want\n",
                &dir.join("kept")
            )
            .expect_err("absent")
        );
        assert!(absent.contains("cannot read"), "{absent}");
        assert!(!dir.join("absent.x").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("kept/absent.expected.x")).expect("expected kept"),
            "want\n"
        );
    }
}

/// Fixtures the Kotlin and TypeScript lane tests share.
#[cfg(test)]
pub(crate) mod lane_testkit {
    use crate::wrapper_common::testkit::{export_of, param_of};
    use api_bones_sdk_model::{Client, Export, Input, Param, Return, Wire, Wrapper};

    /// `client` as an object client.
    pub(crate) fn as_object(client: Client) -> Client {
        Client {
            object: true,
            ..client
        }
    }

    /// A parameter that crosses as an object.
    pub(crate) fn object_param(name: &str) -> Param {
        Param {
            ty: "& WidgetView".to_owned(),
            by_ref: true,
            object: true,
            ..param_of(name)
        }
    }

    /// The synchronous export that compares a pair of objects and answers a bool.
    pub(crate) fn same_widget() -> Export {
        let mut same = Export {
            sync: true,
            ..export_of(
                "same_widget",
                &[],
                Wire::Empty,
                Return::Value(Wire::Wrapper(Wrapper::Bool)),
            )
        };
        same.input = Input::Fields(vec![object_param("a"), object_param("b")]);
        same
    }
}

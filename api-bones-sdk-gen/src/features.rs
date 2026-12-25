// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! `features --crate <dir> [--check]`: the Cargo features that gate the wasm
//! exports of a Layer 2 crate.
//!
//! The crate's sources are read with `api-bones-sdk-model`, the parse the
//! `#[client]` macro uses, and the block between the two marker lines of the
//! crate's `Cargo.toml` is rewritten to hold one feature per `sdk_surfaces` id
//! and per exported method, plus `sdk-all` and `wasm`. With `--check` nothing
//! is written and a block that differs fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use api_bones_sdk_model::{Model, gate_features};
use syn::visit::Visit;

/// The line that opens the generated block.
pub const BEGIN: &str = "# api-bones-sdk-gen features: begin";
/// The line that closes the generated block.
pub const END: &str = "# api-bones-sdk-gen features: end";

/// The feature that turns on the SDK's wasm support.
const WASM: &str = "wasm = [\"api-bones-sdk/wasm\"]";

/// The Rust sources under `dir`, in path order.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(fs::DirEntry::path);
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// [`read_model`] for a generation: first refuses a crate locking an
/// unsupported `api-bones-sdk-macros`. Needs `cargo`, which `read_model` does
/// not.
pub(crate) fn read_supported_model(krate: &Path) -> anyhow::Result<Model> {
    crate::macros_version::check(krate)?;
    read_model(krate)
}

/// The annotated items of every source under `<krate>/src`.
pub fn read_model(krate: &Path) -> anyhow::Result<Model> {
    let mut paths = Vec::new();
    sources(&krate.join("src"), &mut paths)?;
    let mut files = Vec::new();
    for path in &paths {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let file =
            syn::parse_file(&text).with_context(|| format!("cannot parse {}", path.display()))?;
        files.push(file);
    }
    Model::from_files(&files)
        .with_context(|| format!("{} breaks a rule of the SDK macros", krate.display()))
}

/// Whether a source under `<krate>/src` names a SQL item of
/// `api_bones_transport::host`, whose wasm build asks the Node host for a
/// Postgres connection.
pub(crate) fn links_host_sql(krate: &Path) -> anyhow::Result<bool> {
    let mut paths = Vec::new();
    sources(&krate.join("src"), &mut paths)?;
    for path in &paths {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let file =
            syn::parse_file(&text).with_context(|| format!("cannot parse {}", path.display()))?;
        if names_host_sql(&file) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every path of a source, and the local name of every import.
#[derive(Default)]
struct Paths {
    used: Vec<Vec<String>>,
    imports: Vec<(String, Vec<String>)>,
}

impl Paths {
    fn import(&mut self, mut prefix: Vec<String>, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.import(prefix, &path.tree);
            }
            syn::UseTree::Group(group) => {
                for tree in &group.items {
                    self.import(prefix.clone(), tree);
                }
            }
            syn::UseTree::Name(name) => self.bind(prefix, &name.ident, &name.ident),
            syn::UseTree::Rename(name) => self.bind(prefix, &name.ident, &name.rename),
            syn::UseTree::Glob(_) => {
                prefix.push("*".to_owned());
                self.used.push(prefix);
            }
        }
    }

    fn bind(&mut self, mut path: Vec<String>, ident: &syn::Ident, local: &syn::Ident) {
        let mut local = local.to_string();
        if ident != "self" {
            path.push(ident.to_string());
        } else if local == "self" {
            local = path.last().cloned().unwrap_or_default();
        }
        self.used.push(path.clone());
        self.imports.push((local, path));
    }
}

impl<'ast> Visit<'ast> for Paths {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.import(Vec::new(), &item.tree);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments = path.segments.iter().map(|part| part.ident.to_string());
        self.used.push(segments.collect());
        syn::visit::visit_path(self, path);
    }
}

fn names_host_sql(file: &syn::File) -> bool {
    let mut paths = Paths::default();
    paths.visit_file(file);
    paths.used.iter().any(|path| {
        let imported = path.first().and_then(|head| {
            let (_, full) = paths.imports.iter().find(|(local, _)| local == head)?;
            Some(full.iter().chain(&path[1..]).collect::<Vec<_>>())
        });
        let full = imported.unwrap_or_else(|| path.iter().collect());
        matches!(
            full.as_slice(),
            [root, host, item, ..]
                if *root == "api_bones_transport"
                    && *host == "host"
                    && (item.starts_with("sql_") || item.starts_with("Sql") || *item == "*")
        )
    })
}

/// The marker lines and the features between them.
///
/// A constructor's own features (`sdk-<its surface>` and `sdk-m-<its method>`)
/// each imply the feature of the surface of the shared client it takes, so a
/// build that turns the constructor on also compiles the share export it needs.
pub fn render(model: &Model) -> String {
    let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    names.entry("sdk-all".to_owned()).or_default();
    for client in &model.clients {
        names
            .entry(gate_features(&client.surface, "")[1].clone())
            .or_default();
        for export in client.exports.iter().filter(|export| export.gate.is_none()) {
            let [_, surface, method] = gate_features(&export.surface, &export.method);
            names.entry(surface).or_default();
            names.entry(method).or_default();
        }
    }
    for constructor in &model.constructors {
        let arg_surface = model
            .clients
            .iter()
            .find(|client| client.ty == constructor.arg)
            .map(|client| gate_features(&client.surface, "")[1].clone());
        for name in &gate_features(&constructor.surface, &constructor.method)[1..] {
            let implied = names.entry(name.clone()).or_default();
            if let Some(arg_surface) = arg_surface.as_ref().filter(|arg| arg != &name) {
                implied.insert(arg_surface.clone());
            }
        }
    }
    let mut block = format!("{BEGIN}\n");
    for (name, implied) in &names {
        let implied: Vec<String> = implied.iter().map(|name| format!("\"{name}\"")).collect();
        block.push_str(&format!("{name} = [{}]\n", implied.join(", ")));
    }
    block.push_str(WASM);
    block.push('\n');
    block.push_str(END);
    block.push('\n');
    block
}

/// `block` with the `wasm` line of `existing`, the block being replaced, when
/// that line enables more beside the SDK's wasm support.
fn keep_wasm_extras(block: &str, existing: &[&str]) -> String {
    let opening = WASM.trim_end_matches(']');
    match existing.iter().find(|line| line.starts_with(opening)) {
        Some(line) => block.replacen(WASM, line, 1),
        None => block.to_owned(),
    }
}

/// `manifest` with the lines from [`BEGIN`] to [`END`] replaced by `block`.
pub fn splice(manifest: &str, block: &str) -> anyhow::Result<String> {
    let lines: Vec<&str> = manifest.lines().collect();
    let begin = lines.iter().position(|line| line.trim() == BEGIN);
    let end = lines.iter().position(|line| line.trim() == END);
    let (Some(begin), Some(end)) = (begin, end) else {
        bail!("the manifest needs the lines `{BEGIN}` and `{END}` inside its [features] table");
    };
    ensure!(begin < end, "`{BEGIN}` must come before `{END}`");
    let mut out = String::new();
    for line in &lines[..begin] {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&keep_wasm_extras(block, &lines[begin..end]));
    for line in &lines[end + 1..] {
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}

/// Rewrites the block of `<krate>/Cargo.toml`; with `check`, fails instead of
/// rewriting when the block is out of date.
pub fn run(krate: &Path, check: bool) -> anyhow::Result<()> {
    let model = read_supported_model(krate)?;
    let manifest_path = krate.join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path)
        .with_context(|| format!("cannot read {}", manifest_path.display()))?;
    let updated = splice(&manifest, &render(&model))
        .with_context(|| format!("cannot update {}", manifest_path.display()))?;
    if updated == manifest {
        return Ok(());
    }
    if check {
        bail!(
            "{} is out of date; run `api-bones-sdk-gen features --crate {}`",
            manifest_path.display(),
            krate.display()
        );
    }
    fs::write(&manifest_path, updated)
        .with_context(|| format!("cannot write {}", manifest_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: &str = r#"
        #[client(surface = "connect-pagination")]
        impl NumbersClient {
            #[export]
            pub fn list(&self) -> ListCall<generated::sdk::v1::Number> { body() }
        }

        #[client(surface = "connect-batch", proto = generated::sdk::v1)]
        impl WidgetsClient {
            #[export]
            pub async fn get_widget(&self, id: String) -> Result<generated::sdk::v1::Widget, Error> { body() }
            #[export(surface = "connect-write")]
            pub async fn clear(&self) -> Result<(), Error> { body() }
        }

        #[client(surface = "idle")]
        impl IdleClient {}
    "#;

    const MANIFEST: &str = "[package]\nname = \"x\"\n\n[features]\ndefault = []\n# api-bones-sdk-gen features: begin\nsdk-old = []\n# api-bones-sdk-gen features: end\nother = []\n";

    fn model() -> Model {
        Model::from_source(LIB).expect("a model")
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "api-bones-sdk-gen-features-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/nested")).expect("a directory");
        dir
    }

    #[test]
    fn the_block_has_one_feature_per_surface_and_method_and_the_wasm_feature() {
        assert_eq!(
            render(&model()),
            "# api-bones-sdk-gen features: begin\n\
sdk-all = []\n\
sdk-connect-batch = []\n\
sdk-connect-pagination = []\n\
sdk-connect-write = []\n\
sdk-idle = []\n\
sdk-m-clear = []\n\
sdk-m-get_widget = []\n\
sdk-m-list = []\n\
wasm = [\"api-bones-sdk/wasm\"]\n\
# api-bones-sdk-gen features: end\n"
        );
    }

    #[test]
    fn a_constructor_declares_the_features_of_its_surface_and_method() {
        let model = Model::from_source(
            r#"
            #[client(surface = "session", shared)]
            impl SessionClient {
                #[export(sync)]
                pub fn ready(&self) -> bool { body() }
            }
            #[client(surface = "access")]
            impl AccessClient {
                #[export(sync, constructor, ffi = false, surface = "opened")]
                pub fn over_session(session: &SessionClient) -> Self { body() }
            }
            "#,
        )
        .expect("a model");
        let block = render(&model);
        for feature in [
            "sdk-opened = [\"sdk-session\"]",
            "sdk-m-over_session = [\"sdk-session\"]",
            "sdk-access = []",
            "sdk-session = []",
        ] {
            assert!(
                block.lines().any(|line| line == feature),
                "{feature}: {block}"
            );
        }
    }

    #[test]
    fn a_constructor_of_the_surface_of_its_argument_implies_no_feature_of_it() {
        let model = Model::from_source(
            r#"
            #[client(surface = "session", shared)]
            impl SessionClient {
                #[export(sync)]
                pub fn ready(&self) -> bool { body() }
            }
            #[client(surface = "session")]
            impl AccessClient {
                #[export(sync, constructor, ffi = false)]
                pub fn over_session(session: &SessionClient) -> Self { body() }
            }
            "#,
        )
        .expect("a model");
        let block = render(&model);
        for feature in ["sdk-session = []", "sdk-m-over_session = [\"sdk-session\"]"] {
            assert!(
                block.lines().any(|line| line == feature),
                "{feature}: {block}"
            );
        }
    }

    #[test]
    fn a_gated_export_declares_no_feature() {
        let model = Model::from_source(
            "#[client(surface = \"s\")] impl C { #[cfg(feature = \"seed\")] #[export(surface = \"t\", test_only)] pub async fn seed_state(&self) -> Result<(), Error> { body() } }",
        )
        .expect("a model");
        let block = render(&model);
        assert!(block.contains("sdk-s = []"), "{block}");
        assert!(!block.contains("seed"), "{block}");
        assert!(!block.contains("sdk-t = []"), "{block}");
    }

    #[test]
    fn a_crate_without_clients_has_the_two_fixed_features() {
        assert_eq!(
            render(&Model::default()),
            "# api-bones-sdk-gen features: begin\nsdk-all = []\nwasm = [\"api-bones-sdk/wasm\"]\n# api-bones-sdk-gen features: end\n"
        );
    }

    #[test]
    fn splicing_replaces_only_the_lines_between_the_markers() {
        let out = splice(MANIFEST, "# api-bones-sdk-gen features: begin\nsdk-all = []\n# api-bones-sdk-gen features: end\n")
            .expect("spliced");
        assert_eq!(
            out,
            "[package]\nname = \"x\"\n\n[features]\ndefault = []\n# api-bones-sdk-gen features: begin\nsdk-all = []\n# api-bones-sdk-gen features: end\nother = []\n"
        );
    }

    #[test]
    fn splicing_needs_both_markers_in_order() {
        let error = splice("[features]\n", "x\n").expect_err("no markers");
        assert!(error.to_string().contains(BEGIN), "{error}");
        let only_begin = format!("{BEGIN}\n");
        assert!(splice(&only_begin, "x\n").is_err());
        let reversed = format!("{END}\n{BEGIN}\n");
        let error = splice(&reversed, "x\n").expect_err("reversed");
        assert!(error.to_string().contains("must come before"), "{error}");
    }

    #[test]
    fn the_model_is_read_from_every_source_under_src() {
        let dir = scratch("read");
        fs::write(
            dir.join("src/lib.rs"),
            "#[error(emitter = \"e\")] pub enum Failure { #[error(code = \"c\", platform = \"p\")] Gone }",
        )
        .expect("a file");
        fs::write(
            dir.join("src/nested/client.rs"),
            "#[client(surface = \"s\")] impl C { #[export(sync)] pub fn f(&self) {} }",
        )
        .expect("a file");
        fs::write(dir.join("src/notes.txt"), "not rust").expect("a file");
        let model = read_model(&dir).expect("a model");
        assert_eq!(model.errors.len(), 1);
        assert_eq!(model.clients[0].exports[0].method, "f");
        fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_missing_src_an_unparsable_source_and_a_broken_rule_are_reported() {
        let dir = scratch("broken");
        fs::remove_dir_all(dir.join("src")).expect("removed");
        let error = read_model(&dir).expect_err("no src");
        assert!(error.to_string().contains("cannot read"), "{error}");
        fs::create_dir_all(dir.join("src")).expect("a directory");
        fs::write(dir.join("src/lib.rs"), "fn (").expect("a file");
        let error = read_model(&dir).expect_err("unparsable");
        assert!(error.to_string().contains("cannot parse"), "{error}");
        fs::write(
            dir.join("src/lib.rs"),
            "#[client(surface = \"s\")] impl C { #[export] async fn f(&self) -> Result<Widget, Error> { body() } }",
        )
        .expect("a file");
        let error = read_model(&dir).expect_err("a rule");
        assert!(format!("{error:#}").contains("bare name"), "{error:#}");
        fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn running_rewrites_the_manifest_and_check_accepts_the_result() {
        let dir = scratch("run");
        fs::write(dir.join("src/lib.rs"), LIB).expect("a file");
        // The `wasm` feature of the written block names a dependency.
        let manifest = MANIFEST.replace(
            "[features]",
            "[dependencies]\napi-bones-sdk = { path = \"api-bones-sdk\" }\n\n[features]",
        );
        fs::create_dir_all(dir.join("api-bones-sdk/src")).expect("a dependency");
        fs::write(
            dir.join("api-bones-sdk/Cargo.toml"),
            "[package]\nname = \"api-bones-sdk\"\n\n[features]\nwasm = []\n",
        )
        .expect("a file");
        fs::write(dir.join("api-bones-sdk/src/lib.rs"), "").expect("a file");
        fs::write(dir.join("Cargo.toml"), &manifest).expect("a file");
        crate::wrapper_common::testkit::lock(&dir);
        run(&dir, true).expect_err("the block is stale");
        assert_eq!(
            fs::read_to_string(dir.join("Cargo.toml")).expect("read"),
            manifest
        );
        run(&dir, false).expect("rewritten");
        let written = fs::read_to_string(dir.join("Cargo.toml")).expect("read");
        assert!(written.contains("sdk-m-get_widget = []\n"), "{written}");
        assert!(!written.contains("sdk-old"), "{written}");
        assert!(written.ends_with("other = []\n"), "{written}");
        run(&dir, true).expect("up to date");
        run(&dir, false).expect("nothing to rewrite");
        fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn running_needs_a_readable_manifest_with_markers() {
        let dir = scratch("manifest");
        fs::write(dir.join("src/lib.rs"), LIB).expect("a file");
        let error = run(&dir, false).expect_err("no manifest");
        assert!(error.to_string().contains("cannot read"), "{error}");
        let unmarked = "[package]\nname = \"unmarked\"\nversion = \"0.0.0\"\n\n[features]\n";
        fs::write(dir.join("Cargo.toml"), unmarked).expect("a file");
        crate::wrapper_common::testkit::lock(&dir);
        let error = run(&dir, false).expect_err("no markers");
        assert!(format!("{error:#}").contains(BEGIN), "{error:#}");
        fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_sql_item_of_the_transport_host_is_found_however_it_is_spelled() {
        for source in [
            "use api_bones_transport::host::sql_connect;",
            "mod link { use api_bones_transport::host::{SqlConn, SqlRows}; }",
            "use api_bones_transport::host::*;",
            "fn open() { api_bones_transport::host::sql_connect(); }",
            "use api_bones_transport::host; fn open() { host::sql_connect(); }",
            "use api_bones_transport::host::{self as machine}; fn f(_: machine::SqlOpts) {}",
        ] {
            let file = syn::parse_file(source).expect("a source");
            assert!(names_host_sql(&file), "{source}");
        }
    }

    #[test]
    fn a_source_without_the_transport_hosts_sql_items_is_not_linked() {
        for source in [
            "use api_bones_transport::host::{self, read_text};",
            "use other::host::sql_connect;",
            "mod host { pub fn sql_connect() {} } fn f() { host::sql_connect(); }",
            "// api_bones_transport::host::sql_connect\nconst S: &str = \"sql_connect\";",
        ] {
            let file = syn::parse_file(source).expect("a source");
            assert!(!names_host_sql(&file), "{source}");
        }
    }

    #[test]
    fn a_splice_keeps_what_the_wasm_line_also_enables() {
        let kept = "wasm = [\"api-bones-sdk/wasm\", \"api-bones-sdk/raw-client\"]";
        let manifest = format!("[features]\n{BEGIN}\n{kept}\n{END}\n");
        let block = format!("{BEGIN}\nsdk-all = []\n{WASM}\n{END}\n");
        let spliced = splice(&manifest, &block).expect("the markers are there");
        assert_eq!(
            spliced,
            format!("[features]\n{BEGIN}\nsdk-all = []\n{kept}\n{END}\n")
        );
    }
}

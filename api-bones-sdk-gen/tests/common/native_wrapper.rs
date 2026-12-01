// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The runs of `wrapper <language>` the Kotlin and Swift golden tests share:
//! generation over the test service's crate and fixture SPEC, and refusals
//! that leave no package behind.
//!
//! A test that includes this file also declares `mod common`, `mod generated` and `mod options`
//! at its root, and uses every item here.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use crate::common::{descriptor, repo};
use crate::generated::{read, wrapper};
use crate::options::{add_option_field, copy_dir};

/// What differs between the native languages a wrapper is generated for.
pub struct Language {
    /// The `wrapper` subcommand's name.
    pub key: &'static str,
    /// The file of the package a refused run must not have written.
    pub marker: &'static str,
    /// The tracked bindgen output, under the repository root.
    pub bindings: &'static str,
    /// The fixture SPEC the language's golden test runs over.
    pub spec: &'static str,
}

/// A scratch directory of its own for the test `name`, empty. Each call wipes
/// the directory, so two directories of one test take two names.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("api-bones-sdk-gen-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    dir
}

/// The descriptor set of the test service's contract after `edit` changed the
/// copy of its protos under the directory it is given.
pub fn descriptor_edited(name: &str, edit: impl FnOnce(&Path)) -> PathBuf {
    let contract = scratch(&format!("{name}-protos"));
    copy_dir(&repo().join("tests/l2/proto"), &contract);
    edit(&contract);
    api_bones_descriptor_support::compile(&contract, &scratch(&format!("{name}-shipped")))
}

/// The descriptor set of the test service's contract with the optional string
/// `field` added to its `NumbersOptions` message.
pub fn descriptor_with_option(field: &str) -> PathBuf {
    descriptor_edited(&format!("option-{field}"), |contract| {
        add_option_field(contract, field);
    })
}

fn spec_file(name: &str, text: &str) -> PathBuf {
    let path = scratch(&format!("{name}-spec")).join("SPEC.md");
    fs::write(&path, text).expect("a spec");
    path
}

impl Language {
    /// The bindgen output the package is generated over.
    pub fn bindings(&self) -> PathBuf {
        repo().join(self.bindings)
    }

    fn run(&self, spec: &Path, bindings: Option<&Path>, descriptor: &Path, out: &Path) -> Output {
        let mut command = wrapper(self.key, spec, descriptor, out);
        if let Some(bindings) = bindings {
            command.arg("--bindings").arg(bindings);
        }
        command.output().expect("the generator runs")
    }

    /// The package generated from the fixture SPEC and the tracked bindgen
    /// output, in a directory of its own named `name`.
    pub fn generate(&self, name: &str) -> PathBuf {
        let out = scratch(name);
        let output = self.run(
            &spec_file(name, self.spec),
            Some(&self.bindings()),
            descriptor(),
            &out,
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        out
    }

    /// Asserts that the package generated for the fixture SPEC carries no export
    /// of a surface that does not list the package: the client file `client` and
    /// the API surface file `surface` name none of them, and the widgets client
    /// stays.
    pub fn assert_unlisted_surface_left_out(&self, client: &str, surface: &str) {
        let out = self.generate("browser-host-left-out");
        let client = read(&out, client);
        let surface = read(&out, surface);
        let methods = read(&out, "l2-methods.json");
        for text in [&client, &surface, &methods] {
            for left_out in ["SessionClient", "openSession", "whoAmI"] {
                assert!(!text.contains(left_out), "{text}");
            }
        }
        assert!(client.contains("getWidget"), "{client}");
    }

    /// The error of a run over `spec`, `bindings` and `descriptor` that is
    /// refused: it names every text of `says`, and no package is written.
    pub fn refuses_with(
        &self,
        name: &str,
        spec: &str,
        bindings: Option<&Path>,
        descriptor: &Path,
        says: &[&str],
    ) -> String {
        let out = scratch(name);
        let output = self.run(&spec_file(name, spec), bindings, descriptor, &out);
        assert!(!output.status.success(), "the generator accepted {name}");
        assert!(
            !out.join(self.marker).exists(),
            "a refused run wrote a package"
        );
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        for message in says {
            assert!(stderr.contains(message), "{stderr}");
        }
        stderr
    }

    /// The error of a run over `spec` and `bindings` that is refused.
    pub fn refuses(&self, name: &str, spec: &str, bindings: &Path, says: &[&str]) -> String {
        self.refuses_with(name, spec, Some(bindings), descriptor(), says)
    }

    /// The bindgen output with `from` replaced by `to` in `file`, written to
    /// a directory of its own.
    pub fn altered_bindings(&self, name: &str, file: &str, from: &str, to: &str) -> PathBuf {
        let dir = scratch(&format!("{name}-bindings"));
        copy_dir(&self.bindings(), &dir);
        let path = dir.join(file);
        let text = fs::read_to_string(&path).expect("a bindgen file");
        assert!(text.contains(from), "{from} is not in {file}");
        fs::write(&path, text.replace(from, to)).expect("an altered file");
        dir
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The `api-bones-sdk-macros` versions this generator reads: the compatible
//! line of the requirement its own manifest declares.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, anyhow, ensure};
use serde_json::Value;

const MACROS: &str = "api-bones-sdk-macros";

/// Refuses a crate whose locked dependency graph holds an
/// `api-bones-sdk-macros` outside the supported line. A directory without a
/// manifest locks nothing. The lockfile is read, never written.
///
/// # Errors
///
/// An unsupported locked version, a missing or out-of-date `Cargo.lock`, or a
/// manifest `cargo metadata` rejects.
pub(crate) fn check(krate: &Path) -> anyhow::Result<()> {
    let manifest = krate.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(());
    }
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .output()
        .context("cannot start `cargo metadata`")?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Cargo names the flag only when the lockfile is what stopped it.
    let remedy = if stderr.contains("--locked") {
        "the crate needs an up-to-date Cargo.lock; run `cargo generate-lockfile` and commit it\n"
    } else {
        ""
    };
    ensure!(
        output.status.success(),
        "`cargo metadata` failed for {}: {remedy}{}",
        manifest.display(),
        stderr.trim()
    );
    let document: Value =
        serde_json::from_slice(&output.stdout).context("`cargo metadata` did not answer JSON")?;
    let manifest = manifest
        .canonicalize()
        .with_context(|| format!("cannot read the manifest of {}", krate.display()))?;
    let required = requirement(include_str!("../Cargo.toml"))
        .ok_or_else(|| anyhow!("the generator's manifest names no {MACROS} version"))?;
    for version in locked(&document, &manifest) {
        refuse_unsupported(&version, required)
            .with_context(|| format!("cannot generate from {}", krate.display()))?;
    }
    Ok(())
}

/// The version requirement of the macros in a manifest, as written in the
/// checkout (inline table) or as packaged (its own table).
fn requirement(manifest: &str) -> Option<&str> {
    let mut in_table = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_table = line.ends_with(&format!(".{MACROS}]"));
        }
        let inline = line
            .strip_prefix(MACROS)
            .is_some_and(|rest| rest.trim_start().starts_with('='));
        if (inline || in_table)
            && let Some((_, rest)) = line.split_once("version")
        {
            return rest.split('"').nth(1);
        }
    }
    None
}

/// The versions of the macros reachable from the package of `manifest`.
fn locked(document: &Value, manifest: &Path) -> BTreeSet<String> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let packages: BTreeMap<String, Value> = list(&document["packages"])
        .into_iter()
        .filter_map(|package| Some((package["id"].as_str()?.to_owned(), package)))
        .collect();
    let edges: BTreeMap<String, Vec<Value>> = list(&document["resolve"]["nodes"])
        .into_iter()
        .filter_map(|node| Some((node["id"].as_str()?.to_owned(), list(&node["dependencies"]))))
        .collect();
    let mut queue: Vec<String> = packages
        .iter()
        .filter(|(_, package)| {
            package["manifest_path"]
                .as_str()
                .is_some_and(|path| Path::new(path) == manifest)
        })
        .map(|(id, _)| id.clone())
        .collect();
    let mut seen = BTreeSet::new();
    let mut found = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(package) = packages.get(&id)
            && package["name"] == MACROS
            && let Some(version) = package["version"].as_str()
        {
            found.insert(version.to_owned());
        }
        let next = edges.get(&id).into_iter().flatten();
        queue.extend(next.filter_map(Value::as_str).map(str::to_owned));
    }
    found
}

/// The compatible line of a version: its major, and below 1.0 its minor.
fn line_of(version: &str) -> Option<(u64, Option<u64>)> {
    let mut parts = version.trim_start_matches(['^', '=']).split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, (major == 0).then_some(minor)))
}

fn refuse_unsupported(version: &str, required: &str) -> anyhow::Result<()> {
    let supported =
        line_of(required).ok_or_else(|| anyhow!("unreadable {MACROS} requirement {required}"))?;
    let range = match supported {
        (major, Some(minor)) => format!(">={major}.{minor}.0, <{major}.{}.0", minor + 1),
        (major, None) => format!(">={major}.0.0, <{}.0.0", major + 1),
    };
    ensure!(
        line_of(version) == Some(supported),
        "unsupported {MACROS} {version}: api-bones-sdk-gen {} supports {range}",
        env!("CARGO_PKG_VERSION")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Linked only so that cargo holds the requirement `requirement` reads to
    // the macros of this checkout.
    use api_bones_sdk_macros as _;

    #[test]
    fn the_requirement_is_read_from_both_manifest_shapes() {
        let inline = "api-bones-sdk-macros = { path = \"../m\", version = \"0.16.2\" }\n";
        assert_eq!(requirement(inline), Some("0.16.2"));
        let packaged = "[dev-dependencies.api-bones-sdk-macros]\nversion = \"0.16.2\"\n";
        assert_eq!(requirement(packaged), Some("0.16.2"));
        assert_eq!(requirement("[dependencies]\nsyn = \"2\"\n"), None);
        assert!(requirement(include_str!("../Cargo.toml")).is_some());
    }

    #[test]
    fn only_the_compatible_line_is_supported() {
        assert!(refuse_unsupported("0.16.0", "0.16.2").is_ok());
        assert!(refuse_unsupported("1.4.0", "1.2.0").is_ok());
        for (version, required, range) in [
            ("0.13.0", "0.16.2", ">=0.16.0, <0.17.0"),
            ("0.17.0", "0.16.2", ">=0.16.0, <0.17.0"),
            ("2.0.0", "1.2.0", ">=1.0.0, <2.0.0"),
        ] {
            let error = refuse_unsupported(version, required).expect_err("unsupported");
            assert!(error.to_string().contains(version), "{error}");
            assert!(error.to_string().contains(range), "{error}");
        }
    }
}

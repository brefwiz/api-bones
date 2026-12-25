// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The evidence of one pass of a lane run, in a file of its own: a `started`
//! record at launch, then, when the pass concludes, one line per command and a
//! `finished` record.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{State, json};

/// What the name of a pass's evidence file starts with.
pub const EVIDENCE_PREFIX: &str = "sdk-provenance-";

/// What the name of a pass's evidence file ends with.
pub const EVIDENCE_SUFFIX: &str = ".jsonl";

/// One pass of a lane run and the file its evidence goes to.
#[derive(Debug)]
pub struct Pass {
    path: PathBuf,
    contract_sha256: String,
    /// Why the `started` record was not written; the pass then concludes red.
    broken: Option<String>,
}

impl Pass {
    /// Starts the evidence of a pass held to the contract of digest
    /// `contract_sha256`: a new file of `directory` holding the `started`
    /// record. A failure to write it is reported when the pass concludes.
    #[must_use]
    pub fn start(directory: &Path, contract_sha256: &str) -> Self {
        let path = directory.join(file_name());
        let started = format!(
            "{{\"record\":\"started\",\"contract_sha256\":{}}}\n",
            json(contract_sha256)
        );
        let broken = std::fs::create_dir_all(directory)
            .and_then(|()| std::fs::File::create_new(&path))
            .and_then(|mut file| file.write_all(started.as_bytes()))
            .err()
            .map(|error| error.to_string());
        Self {
            path,
            contract_sha256: contract_sha256.to_owned(),
            broken,
        }
    }

    /// The file the pass writes.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends the commands of `state`, then the `finished` record, last so a
    /// cut write never reads as a finished pass.
    pub(super) fn finish(&self, state: &State) -> Result<(), String> {
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        let provenance = &state.provenance;
        let answered = format!(
            "\"package\":{},\"version\":{},\"runtime\":{},\"dispatch_sha256\":{}",
            json(&provenance.package),
            json(&provenance.version),
            json(&provenance.runtime),
            json(&provenance.dispatch_sha256),
        );
        let mut text = String::new();
        for entry in &state.entries {
            let _ = writeln!(
                text,
                "{{\"lane\":{},{answered},\"step\":{},\"export\":{},\"reported\":{}}}",
                json(&entry.lane),
                json(&entry.step),
                json(&entry.subject.key()),
                entry.reported,
            );
        }
        let guards: Vec<String> = state.guards.iter().map(|factory| json(factory)).collect();
        let _ = writeln!(
            text,
            "{{\"record\":\"finished\",\"lane\":{},{answered},\"contract_sha256\":{},\"owed_guards\":[{}]}}",
            json(&provenance.lane),
            json(&self.contract_sha256),
            guards.join(","),
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&self.path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|error| error.to_string())
    }
}

/// A name no other pass takes, so evidence gathered from several passes into
/// one directory never overwrites.
fn file_name() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!(
        "{EVIDENCE_PREFIX}{nanos}-{}-{}{EVIDENCE_SUFFIX}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

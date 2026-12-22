// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A scratch directory removed with its owner.

use std::fs;
use std::path::{Path, PathBuf};

pub struct Scratch(PathBuf);

impl Scratch {
    /// A fresh directory under the system temp directory, its name starting
    /// with `prefix`.
    pub fn new(prefix: &str) -> Self {
        Self::within(&std::env::temp_dir(), prefix)
    }

    /// A fresh directory under `parent`, its name starting with `prefix`.
    pub fn within(parent: &Path, prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock")
            .as_nanos();
        let dir = parent.join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("a scratch directory");
        Self(dir)
    }

    pub fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

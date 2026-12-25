// SPDX-License-Identifier: MIT
//! Reading the identifying header of a serialized manifest.

use core::fmt;

use prost_reflect::{DynamicMessage, Value};

use crate::pool::shipped;

/// The newest revision of the manifest contract this crate compiles and reads;
/// a manifest carries it when a template declares `handles`.
pub const MANIFEST_FORMAT: u32 = 2;

/// The oldest revision read, and the one a manifest without `handles` carries.
pub(crate) const BASE_FORMAT: u32 = 1;

/// The fields of a manifest an admitting reader compares before trusting it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestHeader {
    pub format: u32,
    pub product: String,
    pub version: String,
    pub commit: String,
    pub declaration_digest: String,
}

/// A serialized manifest a reader refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// The bytes are not a serialized `AutomationManifest`, or carry what
    /// their declared revision does not have.
    Undecodable(String),
    /// The manifest declares a revision this reader does not know, including 0.
    UnknownFormat(u32),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undecodable(why) => write!(f, "manifest does not decode: {why}"),
            Self::UnknownFormat(found) => write!(
                f,
                "manifest format {found} is not supported; supported formats: {BASE_FORMAT} to {MANIFEST_FORMAT}"
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Read the header of a serialized `AutomationManifest`, refusing any format
/// outside 1 to [`MANIFEST_FORMAT`] and a format 1 manifest carrying `handles`.
///
/// # Errors
///
/// [`ManifestError`] when the bytes do not decode, name another format or carry
/// `handles` under format 1.
pub fn read_header(manifest: &[u8]) -> Result<ManifestHeader, ManifestError> {
    let message = DynamicMessage::decode(shipped("bones.v1.AutomationManifest"), manifest)
        .map_err(|e| ManifestError::Undecodable(e.to_string()))?;
    let text = |name: &str| {
        message
            .get_field_by_name(name)
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let format = message
        .get_field_by_name("format")
        .and_then(|v| v.as_u32())
        .unwrap_or_default();
    if !(BASE_FORMAT..=MANIFEST_FORMAT).contains(&format) {
        return Err(ManifestError::UnknownFormat(format));
    }
    let handles = message
        .get_field_by_name("templates")
        .and_then(|v| {
            v.as_list().map(|list| {
                list.iter()
                    .filter_map(Value::as_message)
                    .any(declares_handles)
            })
        })
        .unwrap_or_default();
    if format == BASE_FORMAT && handles {
        return Err(ManifestError::Undecodable(format!(
            "format {BASE_FORMAT} carries handles, which needs format {MANIFEST_FORMAT}"
        )));
    }
    Ok(ManifestHeader {
        format,
        product: text("product"),
        version: text("version"),
        commit: text("commit"),
        declaration_digest: text("declaration_digest"),
    })
}

/// Whether the document of an `AutomationTemplate` takes tasks.
pub(crate) fn declares_handles(template: &DynamicMessage) -> bool {
    template
        .get_field_by_name("document")
        .is_some_and(|document| {
            document.as_message().is_some_and(|document| {
                document
                    .get_field_by_name("handles")
                    .is_some_and(|handles| handles.as_list().is_some_and(|list| !list.is_empty()))
            })
        })
}

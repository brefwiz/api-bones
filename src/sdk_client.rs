// SPDX-License-Identifier: MIT

//! The identity an SDK client reports on every request.
//!
//! Every SDK sets one request header, [`SDK_CLIENT_HEADER`], whose value reads
//! `<language>/<semver>;core=<semver>;runtime=<runtime>` (ASCII, at most
//! [`SDK_CLIENT_MAX_BYTES`] bytes). The SDKs format it with [`format_header`];
//! the servers read it with [`ClientIdentity::parse`], which never fails a
//! request: a missing header is [`ClientIdentity::Unknown`] and a malformed,
//! oversized or unlisted one is [`ClientIdentity::Other`]. Versions are
//! reduced to their `major.minor` bucket, and [`BucketCap`] bounds the number
//! of distinct buckets a process admits per language.
//!
//! The value is self-reported. It is never an authorization, rate-limit or
//! routing input.

#[cfg(all(not(feature = "std"), feature = "alloc"))]
use alloc::{collections::BTreeSet, format, string::String};
use core::fmt;
#[cfg(feature = "std")]
use std::collections::BTreeSet;

/// The request header carrying the SDK client identity.
pub const SDK_CLIENT_HEADER: &str = "x-client-sdk";

/// The longest header value a server reads; a longer one is [`ClientIdentity::Other`].
pub const SDK_CLIENT_MAX_BYTES: usize = 128;

/// The distinct version buckets a [`BucketCap`] admits per language.
pub const MAX_BUCKETS_PER_LANGUAGE: usize = 64;

/// The longest semver text either version field may carry.
const MAX_VERSION_BYTES: usize = 40;

/// The label of a request that carried no identity header.
const UNKNOWN_LABEL: &str = "unknown";

/// The label of a request whose identity header is malformed, oversized,
/// unlisted, or past the bucket cap.
const OTHER_LABEL: &str = "other";

/// An SDK implementation language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum SdkLanguage {
    /// The Rust SDK (the FFI bindings report this too).
    Rust,
    /// The TypeScript SDK (its core is the wasm module).
    TypeScript,
}

impl SdkLanguage {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
        }
    }

    /// The language a wire spelling names, if listed.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "rust" => Some(Self::Rust),
            "typescript" => Some(Self::TypeScript),
            _ => None,
        }
    }
}

/// The runtime an SDK client executes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum SdkRuntime {
    /// A native process.
    Native,
    /// A browser page.
    Browser,
    /// A Node.js process.
    Node,
}

impl SdkRuntime {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Browser => "browser",
            Self::Node => "node",
        }
    }

    /// The runtime a wire spelling names, if listed.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "native" => Some(Self::Native),
            "browser" => Some(Self::Browser),
            "node" => Some(Self::Node),
            _ => None,
        }
    }
}

/// The `major.minor` part of a semver, the granularity servers record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VersionBucket {
    major: u32,
    minor: u32,
}

impl VersionBucket {
    /// The major version.
    #[must_use]
    pub const fn major(self) -> u32 {
        self.major
    }

    /// The minor version.
    #[must_use]
    pub const fn minor(self) -> u32 {
        self.minor
    }
}

impl fmt::Display for VersionBucket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// A version handed to [`format_header`] is not a semver of at most 40 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("sdk client version must be a semver of at most 40 bytes")]
pub struct InvalidSdkVersion;

/// Format the identity header value an SDK sends.
///
/// `version` is the SDK package version and `core_version` the version of the
/// Rust core it runs on; both must be `MAJOR.MINOR.PATCH` with an optional
/// `-prerelease` and `+build` suffix.
///
/// # Errors
///
/// [`InvalidSdkVersion`] when either version is not such a semver of at most
/// 40 bytes.
pub fn format_header(
    language: SdkLanguage,
    version: &str,
    core_version: &str,
    runtime: SdkRuntime,
) -> Result<String, InvalidSdkVersion> {
    parse_semver(version).ok_or(InvalidSdkVersion)?;
    parse_semver(core_version).ok_or(InvalidSdkVersion)?;
    Ok(format!(
        "{}/{version};core={core_version};runtime={}",
        language.as_str(),
        runtime.as_str()
    ))
}

/// A listed client: its language, version bucket and runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownClient {
    /// The SDK language.
    pub language: SdkLanguage,
    /// The SDK version, reduced to `major.minor`.
    pub bucket: VersionBucket,
    /// The runtime the SDK reported.
    pub runtime: SdkRuntime,
}

/// What a server concludes from the identity header of one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClientIdentity {
    /// No identity header.
    Unknown,
    /// A malformed, oversized or unlisted identity header.
    Other,
    /// A well-formed header naming a listed language and runtime.
    Known(KnownClient),
}

impl ClientIdentity {
    /// Read the raw header value (`None` when the header is absent).
    #[must_use]
    pub fn parse(raw: Option<&[u8]>) -> Self {
        let Some(raw) = raw else {
            return Self::Unknown;
        };
        if raw.len() > SDK_CLIENT_MAX_BYTES || !raw.iter().all(|byte| (0x20..=0x7e).contains(byte))
        {
            return Self::Other;
        }
        core::str::from_utf8(raw)
            .ok()
            .and_then(parse_known)
            .map_or(Self::Other, Self::Known)
    }

    /// The metric/log label of the language: `rust`, `typescript`, `unknown` or `other`.
    #[must_use]
    pub const fn language_label(&self) -> &'static str {
        match self {
            Self::Unknown => UNKNOWN_LABEL,
            Self::Other => OTHER_LABEL,
            Self::Known(known) => known.language.as_str(),
        }
    }

    /// The metric/log label of the version: `major.minor`, `unknown` or `other`.
    #[must_use]
    pub fn version_label(&self) -> String {
        match self {
            Self::Unknown => String::from(UNKNOWN_LABEL),
            Self::Other => String::from(OTHER_LABEL),
            Self::Known(known) => format!("{}", known.bucket),
        }
    }

    /// The metric/log label of the runtime: a runtime name, `unknown` or `other`.
    #[must_use]
    pub const fn runtime_label(&self) -> &'static str {
        match self {
            Self::Unknown => UNKNOWN_LABEL,
            Self::Other => OTHER_LABEL,
            Self::Known(known) => known.runtime.as_str(),
        }
    }
}

/// Bounds the distinct `(language, version bucket)` pairs a process admits.
///
/// A pair seen before always passes. A new pair passes while its language
/// holds fewer than [`MAX_BUCKETS_PER_LANGUAGE`] pairs; past that it is
/// reported as [`ClientIdentity::Other`], so label cardinality stays bounded
/// whatever clients send.
#[derive(Debug, Default)]
pub struct BucketCap {
    seen: BTreeSet<(SdkLanguage, VersionBucket)>,
}

impl BucketCap {
    /// An empty cap.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            seen: BTreeSet::new(),
        }
    }

    /// The number of distinct pairs admitted so far.
    #[must_use]
    pub fn admitted_count(&self) -> usize {
        self.seen.len()
    }

    /// Admit `identity`, or turn a new bucket past the cap into `Other`.
    pub fn admit(&mut self, identity: ClientIdentity) -> ClientIdentity {
        match identity {
            ClientIdentity::Known(known) => self.admit_known(known),
            unlisted => unlisted,
        }
    }

    fn admit_known(&mut self, known: KnownClient) -> ClientIdentity {
        let key = (known.language, known.bucket);
        if self.seen.contains(&key) {
            return ClientIdentity::Known(known);
        }
        let held = self
            .seen
            .iter()
            .filter(|(language, _)| *language == known.language)
            .count();
        if held >= MAX_BUCKETS_PER_LANGUAGE {
            return ClientIdentity::Other;
        }
        self.seen.insert(key);
        ClientIdentity::Known(known)
    }
}

fn parse_known(value: &str) -> Option<KnownClient> {
    let mut parts = value.split(';');
    let (language, version) = parts.next()?.split_once('/')?;
    let core_version = parts.next()?.strip_prefix("core=")?;
    let runtime = parts.next()?.strip_prefix("runtime=")?;
    if parts.next().is_some() {
        return None;
    }
    parse_semver(core_version)?;
    Some(KnownClient {
        language: SdkLanguage::parse(language)?,
        bucket: parse_semver(version)?,
        runtime: SdkRuntime::parse(runtime)?,
    })
}

/// `MAJOR.MINOR.PATCH` with an optional `-prerelease` / `+build` suffix.
fn parse_semver(text: &str) -> Option<VersionBucket> {
    if text.len() > MAX_VERSION_BYTES {
        return None;
    }
    let (numbers, suffix) = text.split_at(text.find(['-', '+']).unwrap_or(text.len()));
    let suffix_ok = suffix.is_empty()
        || (suffix.len() > 1
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+')));
    if !suffix_ok {
        return None;
    }
    let mut parts = numbers.split('.');
    let major = parse_number(parts.next()?)?;
    let minor = parse_number(parts.next()?)?;
    parse_number(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some(VersionBucket { major, minor })
}

fn parse_number(part: &str) -> Option<u32> {
    if part.is_empty()
        || (part.len() > 1 && part.starts_with('0'))
        || !part.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    part.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(value: &str) -> KnownClient {
        match ClientIdentity::parse(Some(value.as_bytes())) {
            ClientIdentity::Known(known) => known,
            other => panic!("expected a known client for {value}, got {other:?}"),
        }
    }

    fn parse_text(value: &str) -> ClientIdentity {
        ClientIdentity::parse(Some(value.as_bytes()))
    }

    #[test]
    fn format_round_trips_every_language_and_runtime() {
        for language in [SdkLanguage::Rust, SdkLanguage::TypeScript] {
            for runtime in [SdkRuntime::Native, SdkRuntime::Browser, SdkRuntime::Node] {
                let value = format_header(language, "1.2.3", "4.5.6", runtime).unwrap();
                let client = known(&value);
                assert_eq!(client.language, language);
                assert_eq!(client.runtime, runtime);
                assert_eq!(client.bucket.major(), 1);
                assert_eq!(client.bucket.minor(), 2);
            }
        }
    }

    #[test]
    fn format_spells_the_documented_shape() {
        let value = format_header(SdkLanguage::Rust, "0.54.2", "0.85.0", SdkRuntime::Native);
        assert_eq!(
            value.unwrap(),
            "rust/0.54.2;core=0.85.0;runtime=native".to_owned()
        );
    }

    #[test]
    fn format_refuses_an_invalid_package_version() {
        let value = format_header(SdkLanguage::Rust, "1.2", "1.2.3", SdkRuntime::Native);
        assert_eq!(value, Err(InvalidSdkVersion));
    }

    #[test]
    fn format_refuses_an_invalid_core_version() {
        let value = format_header(SdkLanguage::Rust, "1.2.3", "latest", SdkRuntime::Native);
        assert_eq!(value, Err(InvalidSdkVersion));
    }

    #[test]
    fn invalid_version_error_names_the_rule() {
        assert_eq!(
            InvalidSdkVersion.to_string(),
            "sdk client version must be a semver of at most 40 bytes"
        );
    }

    #[test]
    fn the_longest_formatted_value_fits_the_cap() {
        let version = format!("1.2.3-{}", "a".repeat(34));
        assert_eq!(version.len(), MAX_VERSION_BYTES);
        let value = format_header(
            SdkLanguage::TypeScript,
            &version,
            &version,
            SdkRuntime::Browser,
        )
        .unwrap();
        assert!(value.len() <= SDK_CLIENT_MAX_BYTES);
        assert_eq!(known(&value).language, SdkLanguage::TypeScript);
    }

    #[test]
    fn a_version_over_forty_bytes_is_refused() {
        let version = format!("1.2.3-{}", "a".repeat(35));
        let value = format_header(SdkLanguage::Rust, &version, "1.2.3", SdkRuntime::Node);
        assert_eq!(value, Err(InvalidSdkVersion));
    }

    #[test]
    fn a_missing_header_is_unknown() {
        assert_eq!(ClientIdentity::parse(None), ClientIdentity::Unknown);
    }

    #[test]
    fn prerelease_and_build_suffixes_bucket_by_major_minor() {
        let client = known("typescript/10.20.30-rc.1+build.5;core=1.0.0-beta;runtime=browser");
        assert_eq!(client.bucket.to_string(), "10.20");
    }

    #[test]
    fn malformed_values_are_other() {
        for value in [
            "",
            "rust",
            "rust/1.2.3",
            "rust/1.2.3;core=1.2.3",
            "rust/1.2.3;core=1.2.3;runtime=native;extra=1",
            "rust/1.2.3;core=1.2.3;runtime",
            "rust/1.2.3;kore=1.2.3;runtime=native",
            "rust/1.2.3;core=1.2.3;mode=native",
            "rust1.2.3;core=1.2.3;runtime=native",
            "rust/1.2.3;core=bad;runtime=native",
            "rust/bad;core=1.2.3;runtime=native",
        ] {
            assert_eq!(parse_text(value), ClientIdentity::Other, "{value}");
        }
    }

    #[test]
    fn unlisted_language_and_runtime_are_other() {
        assert_eq!(
            parse_text("go/1.2.3;core=1.2.3;runtime=native"),
            ClientIdentity::Other
        );
        assert_eq!(
            parse_text("rust/1.2.3;core=1.2.3;runtime=admin"),
            ClientIdentity::Other
        );
    }

    #[test]
    fn a_spoofed_value_is_other() {
        assert_eq!(
            parse_text("rust/999.0.0;runtime=admin"),
            ClientIdentity::Other
        );
    }

    #[test]
    fn an_oversized_value_is_other() {
        let valid = "rust/1.2.3;core=1.2.3;runtime=native";
        let padded = format!("{valid}{}", " ".repeat(SDK_CLIENT_MAX_BYTES));
        assert_eq!(parse_text(&padded), ClientIdentity::Other);
    }

    #[test]
    fn control_and_non_ascii_bytes_are_other() {
        for raw in [
            b"rust/1.2.3;core=1.2.3;runtime=native\n".as_slice(),
            b"rust/1.2.3;core=1.2.3;runtime=native\x7f".as_slice(),
            b"rust/1.2.3;core=1.2.3;runtime=nativ\xc3\xa9".as_slice(),
            b"\xff\xfe".as_slice(),
        ] {
            assert_eq!(ClientIdentity::parse(Some(raw)), ClientIdentity::Other);
        }
    }

    #[test]
    fn semver_rejects_each_malformed_shape() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "1..3",
            "-1.2.3",
            "+1.2.3",
            "1.2.3-",
            "1.2.3+",
            "1.2.3-a b",
            "1.2.3-é",
            "4294967296.0.0",
        ] {
            assert_eq!(parse_semver(text), None, "{text}");
        }
    }

    #[test]
    fn semver_accepts_zero_components_and_the_u32_ceiling() {
        let bucket = parse_semver("0.0.0").unwrap();
        assert_eq!((bucket.major(), bucket.minor()), (0, 0));
        let bucket = parse_semver("4294967295.4294967295.0").unwrap();
        assert_eq!(bucket.major(), u32::MAX);
    }

    #[test]
    fn labels_follow_the_identity() {
        let client = ClientIdentity::Known(known("rust/1.2.3;core=1.2.3;runtime=node"));
        assert_eq!(client.language_label(), "rust");
        assert_eq!(client.version_label(), "1.2");
        assert_eq!(client.runtime_label(), "node");
        assert_eq!(ClientIdentity::Unknown.language_label(), "unknown");
        assert_eq!(ClientIdentity::Unknown.version_label(), "unknown");
        assert_eq!(ClientIdentity::Unknown.runtime_label(), "unknown");
        assert_eq!(ClientIdentity::Other.language_label(), "other");
        assert_eq!(ClientIdentity::Other.version_label(), "other");
        assert_eq!(ClientIdentity::Other.runtime_label(), "other");
    }

    #[test]
    fn language_and_runtime_spellings_parse_back() {
        for language in [SdkLanguage::Rust, SdkLanguage::TypeScript] {
            assert_eq!(SdkLanguage::parse(language.as_str()), Some(language));
        }
        for runtime in [SdkRuntime::Native, SdkRuntime::Browser, SdkRuntime::Node] {
            assert_eq!(SdkRuntime::parse(runtime.as_str()), Some(runtime));
        }
        assert_eq!(SdkLanguage::parse("go"), None);
        assert_eq!(SdkRuntime::parse("admin"), None);
    }

    #[test]
    fn language_and_runtime_spellings_are_stable() {
        assert_eq!(SdkLanguage::Rust.as_str(), "rust");
        assert_eq!(SdkLanguage::TypeScript.as_str(), "typescript");
        assert_eq!(SdkRuntime::Native.as_str(), "native");
        assert_eq!(SdkRuntime::Browser.as_str(), "browser");
        assert_eq!(SdkRuntime::Node.as_str(), "node");
    }

    fn client_at(language: &str, minor: u32) -> ClientIdentity {
        parse_text(&format!("{language}/1.{minor}.0;core=1.0.0;runtime=native"))
    }

    #[test]
    fn the_cap_admits_sixty_four_buckets_per_language_then_other() {
        let mut cap = BucketCap::new();
        assert_eq!(cap.admitted_count(), 0);
        for minor in 0..64 {
            let admitted = cap.admit(client_at("rust", minor));
            assert_eq!(admitted, client_at("rust", minor));
        }
        assert_eq!(cap.admitted_count(), MAX_BUCKETS_PER_LANGUAGE);
        assert_eq!(cap.admit(client_at("rust", 64)), ClientIdentity::Other);
        assert_eq!(cap.admitted_count(), MAX_BUCKETS_PER_LANGUAGE);
    }

    #[test]
    fn a_bucket_admitted_before_the_cap_still_passes_after_it() {
        let mut cap = BucketCap::new();
        for minor in 0..65 {
            cap.admit(client_at("rust", minor));
        }
        assert_eq!(cap.admit(client_at("rust", 0)), client_at("rust", 0));
    }

    #[test]
    fn each_language_holds_its_own_cap() {
        let mut cap = BucketCap::new();
        for minor in 0..64 {
            cap.admit(client_at("rust", minor));
        }
        assert_eq!(
            cap.admit(client_at("typescript", 0)),
            client_at("typescript", 0)
        );
        assert_eq!(cap.admitted_count(), MAX_BUCKETS_PER_LANGUAGE + 1);
    }

    #[test]
    fn the_cap_passes_unknown_and_other_without_counting() {
        let mut cap = BucketCap::new();
        assert_eq!(cap.admit(ClientIdentity::Unknown), ClientIdentity::Unknown);
        assert_eq!(cap.admit(ClientIdentity::Other), ClientIdentity::Other);
        assert_eq!(cap.admitted_count(), 0);
    }
}

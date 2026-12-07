// SPDX-License-Identifier: MIT
//! Default `If-Match` precondition, attached from the transport.
//!
//! A Connect handler enforcing [`crate::connect::check_if_match`] rejects a
//! write missing the header — but nothing built into a Rust client ever
//! attached one, so every call site had to remember it by hand. This module
//! is the Rust half of `api-bones-connect-ts/src/precondition.ts`: the same
//! decision, read from the same generated policy artifact
//! (`connect-method-policy.json`), so a Rust service, CLI, or test harness
//! gets the same default a browser SDK gets.
//!
//! `retry_eligibility` notes this
//! artifact "has no Rust equivalent yet" for retry eligibility; this module
//! is that equivalent, scoped to the one field precondition needs.

use std::collections::HashMap;
use std::sync::Arc;

use connectrpc::client::{BoxFuture, ClientBody, ClientTransport};
use http::{HeaderValue, Request, Response};

use super::SendsThrough;

/// The wildcard, last-write-wins precondition every hand-written call site
/// used before this existed.
pub const IF_MATCH_ANY: &str = "*";

/// The declared idempotency contract for one RPC, the one field this module
/// needs out of the generated policy document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Idempotency {
    NoSideEffects,
    Idempotent,
    /// A write declared knowingly not retry-safe.
    NonIdempotent,
    Unspecified,
}

impl Idempotency {
    /// An unknown value reads as the most conservative contract
    /// (`NonIdempotent`): mutating, so preconditioned.
    fn parse(s: &str) -> Self {
        match s {
            "NO_SIDE_EFFECTS" => Self::NoSideEffects,
            "IDEMPOTENT" => Self::Idempotent,
            "UNSPECIFIED" => Self::Unspecified,
            _ => Self::NonIdempotent,
        }
    }

    /// Whether a method with this contract mutates state and is therefore
    /// preconditioned by default. Mirrors
    /// `isPreconditionedMethod` in `precondition.ts`: only a declared
    /// `NO_SIDE_EFFECTS` read is exempt.
    #[must_use]
    pub fn is_preconditioned(self) -> bool {
        !matches!(self, Self::NoSideEffects)
    }
}

/// The `schemaVersion` values of `connect-method-policy.json` this reader
/// understands.
pub const SUPPORTED_POLICY_SCHEMA_VERSIONS: &[u64] = &[1, 2, 3];

/// The policy document carries a `schemaVersion` this reader does not know,
/// or none at all.
///
/// Indexing such a document as empty would leave every mutating call without
/// its default `If-Match` and surface only as `412` responses at the first
/// write, so it is refused when the policy is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedPolicySchema {
    /// What the document carries under `schemaVersion`, rendered as JSON;
    /// `missing` when the key is absent.
    pub found: String,
}

impl core::fmt::Display for UnsupportedPolicySchema {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let supported: Vec<String> = SUPPORTED_POLICY_SCHEMA_VERSIONS
            .iter()
            .map(u64::to_string)
            .collect();
        write!(
            f,
            "connect-method-policy.json schemaVersion {} is not supported; supported versions: {}",
            self.found,
            supported.join(", ")
        )
    }
}

impl std::error::Error for UnsupportedPolicySchema {}

/// Parse `connect-method-policy.json` into an RPC-identity → idempotency
/// index.
///
/// # Errors
///
/// [`UnsupportedPolicySchema`] when the document's `schemaVersion` is
/// missing, not a whole number, or not in
/// [`SUPPORTED_POLICY_SCHEMA_VERSIONS`]. Build the client with the index only
/// after this succeeds, so an incompatible artifact stops client
/// construction instead of surfacing as a `412` on the first write.
///
/// Inside a supported document it fails CLOSED to an empty map on any
/// malformed or duplicated entry, exactly like `indexGeneratedPolicy` on the
/// TypeScript side: a policy that cannot be trusted in full guards nothing,
/// rather than guarding the subset that happened to parse. A string that is
/// not JSON at all (including "no such file") also yields an empty map, which
/// disables the default precondition entirely — a client that ships with no
/// policy behaves exactly as it did before this existed.
pub fn index_generated_policy(
    json: &str,
) -> Result<HashMap<String, Idempotency>, UnsupportedPolicySchema> {
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(json) else {
        return Ok(HashMap::new());
    };
    check_policy_schema(&doc)?;
    Ok(index_methods(&doc))
}

/// The one definition of which `schemaVersion` values a policy reader accepts.
pub(crate) fn check_policy_schema(doc: &serde_json::Value) -> Result<(), UnsupportedPolicySchema> {
    let version = doc.get("schemaVersion");
    let supported = version
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|v| SUPPORTED_POLICY_SCHEMA_VERSIONS.contains(&v));
    if supported {
        Ok(())
    } else {
        Err(UnsupportedPolicySchema {
            found: version.map_or_else(|| "missing".to_owned(), ToString::to_string),
        })
    }
}

fn index_methods(doc: &serde_json::Value) -> HashMap<String, Idempotency> {
    let mut index = HashMap::new();
    let Some(methods) = doc.get("methods").and_then(serde_json::Value::as_array) else {
        return HashMap::new();
    };
    for entry in methods {
        let (Some(rpc), Some(procedure), Some(idempotency)) = (
            entry.get("rpc").and_then(serde_json::Value::as_str),
            entry.get("procedure").and_then(serde_json::Value::as_str),
            entry
                .get("idempotency")
                .and_then(serde_json::Value::as_str)
                .map(Idempotency::parse),
        ) else {
            return HashMap::new();
        };
        if procedure != "unary" || !rpc.starts_with('/') || index.contains_key(rpc) {
            return HashMap::new();
        }
        index.insert(rpc.to_owned(), idempotency);
    }
    index
}

/// A [`ClientTransport`] that attaches `if-match: *` to a mutating call the
/// caller named no precondition for.
///
/// Wraps any transport rather than replacing it — same shape as `retry.ts`'s
/// interceptor, but built at this layer because `connectrpc`'s generated
/// clients expose no client-side interceptor chain (see
/// [`connectrpc::client::ClientTransport::send`]): the request's URI path
/// already carries the RPC identity (`/pkg.Service/Method`), which is all the
/// policy lookup needs.
///
/// A caller-supplied `if-match` (a real `ETag`, for conflict detection) is
/// never overridden.
#[derive(Clone)]
pub struct PreconditionedTransport<T> {
    inner: T,
    policy: Arc<HashMap<String, Idempotency>>,
}

impl<T> PreconditionedTransport<T> {
    /// Wrap `inner`, guarding calls per `policy` (see
    /// [`index_generated_policy`]).
    #[must_use]
    pub fn new(inner: T, policy: HashMap<String, Idempotency>) -> Self {
        Self {
            inner,
            policy: Arc::new(policy),
        }
    }
}

impl<T: SendsThrough> SendsThrough for PreconditionedTransport<T> {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        self.inner.sends_through(visit);
    }
}

impl<T: ClientTransport> ClientTransport for PreconditionedTransport<T> {
    type ResponseBody = T::ResponseBody;
    type Error = T::Error;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        let preconditioned = self
            .policy
            .get(request.uri().path())
            .is_some_and(|idempotency| idempotency.is_preconditioned());
        if preconditioned && !request.headers().contains_key("if-match") {
            request
                .headers_mut()
                .insert("if-match", HeaderValue::from_static(IF_MATCH_ANY));
        }
        self.inner.send(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use connectrpc::ConnectError;
    use http_body_util::Empty;
    use std::sync::Mutex;

    fn policy_json() -> &'static str {
        r#"{
            "schemaVersion": 1,
            "methods": [
                {"rpc": "/pkg.v1.Svc/Update", "procedure": "unary", "idempotency": "IDEMPOTENT"},
                {"rpc": "/pkg.v1.Svc/Get", "procedure": "unary", "idempotency": "NO_SIDE_EFFECTS"}
            ]
        }"#
    }

    #[test]
    fn indexes_a_well_formed_policy() {
        for schema_version in SUPPORTED_POLICY_SCHEMA_VERSIONS {
            let json = policy_json().replace(
                "\"schemaVersion\": 1",
                &format!("\"schemaVersion\": {schema_version}"),
            );
            let index = index_generated_policy(&json).unwrap();
            assert_eq!(index.len(), 2);
            assert!(index["/pkg.v1.Svc/Update"].is_preconditioned());
            assert!(!index["/pkg.v1.Svc/Get"].is_preconditioned());
        }
    }

    #[test]
    fn non_idempotent_is_preconditioned() {
        let json = r#"{"schemaVersion": 1, "methods": [
            {"rpc": "/pkg.v1.Svc/Charge", "procedure": "unary", "idempotency": "NON_IDEMPOTENT"}
        ]}"#;
        let index = index_generated_policy(json).unwrap();
        assert_eq!(index["/pkg.v1.Svc/Charge"], Idempotency::NonIdempotent);
        assert!(index["/pkg.v1.Svc/Charge"].is_preconditioned());
    }

    #[test]
    fn unknown_idempotency_reads_as_mutating_without_failing_the_policy() {
        let json = r#"{"schemaVersion": 1, "methods": [
            {"rpc": "/pkg.v1.Svc/Get", "procedure": "unary", "idempotency": "NO_SIDE_EFFECTS"},
            {"rpc": "/pkg.v1.Svc/Future", "procedure": "unary", "idempotency": "SOMETHING_NEW"}
        ]}"#;
        let index = index_generated_policy(json).unwrap();
        assert_eq!(index.len(), 2);
        assert!(index["/pkg.v1.Svc/Future"].is_preconditioned());
    }

    #[test]
    fn sensitivity_does_not_affect_the_idempotency_reader() {
        let json = r#"{"schemaVersion": 1, "methods": [
            {"rpc": "/pkg.v1.Svc/Get", "procedure": "unary", "idempotency": "NO_SIDE_EFFECTS", "sensitivity": "SENSITIVE"}
        ]}"#;
        let index = index_generated_policy(json).unwrap();
        assert!(!index["/pkg.v1.Svc/Get"].is_preconditioned());
    }

    #[test]
    fn fails_closed_on_malformed_or_duplicate_entries() {
        assert!(index_generated_policy("not json").unwrap().is_empty());
        let dup = r#"{"schemaVersion": 1, "methods": [
            {"rpc": "/pkg.v1.Svc/Update", "procedure": "unary", "idempotency": "IDEMPOTENT"},
            {"rpc": "/pkg.v1.Svc/Update", "procedure": "unary", "idempotency": "IDEMPOTENT"}
        ]}"#;
        assert!(index_generated_policy(dup).unwrap().is_empty());
        let no_methods = r#"{"schemaVersion": 2}"#;
        assert!(index_generated_policy(no_methods).unwrap().is_empty());
    }

    #[test]
    fn refuses_an_unsupported_schema_version_naming_it_and_the_supported_ones() {
        let err = index_generated_policy(r#"{"schemaVersion": 4, "methods": []}"#).unwrap_err();
        assert_eq!(err.found, "4");
        assert_eq!(
            err.to_string(),
            "connect-method-policy.json schemaVersion 4 is not supported; supported versions: 1, 2, 3"
        );
        let _: &dyn std::error::Error = &err;
    }

    #[test]
    fn refuses_a_missing_or_non_numeric_schema_version() {
        for (json, found) in [
            (r#"{"methods": []}"#, "missing"),
            (r#"{"schemaVersion": "2", "methods": []}"#, "\"2\""),
            (r#"{"schemaVersion": null, "methods": []}"#, "null"),
            (r#"{"schemaVersion": 1.5, "methods": []}"#, "1.5"),
            (r#"{"schemaVersion": 0, "methods": []}"#, "0"),
            ("[]", "missing"),
        ] {
            assert_eq!(
                index_generated_policy(json).unwrap_err().found,
                found,
                "{json}"
            );
        }
    }

    #[derive(Clone)]
    struct RecordingTransport {
        seen_headers: Arc<Mutex<Vec<http::HeaderMap>>>,
    }

    impl ClientTransport for RecordingTransport {
        type ResponseBody = Empty<bytes::Bytes>;
        type Error = ConnectError;

        fn send(
            &self,
            request: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
            self.seen_headers
                .lock()
                .unwrap()
                .push(request.headers().clone());
            Box::pin(async { Ok(Response::new(Empty::new())) })
        }
    }

    fn request(path: &str, if_match: Option<&str>) -> Request<ClientBody> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("https://svc{path}"));
        if let Some(value) = if_match {
            builder = builder.header("if-match", value);
        }
        builder
            .body(connectrpc::client::full_body(bytes::Bytes::new()))
            .unwrap()
    }

    #[tokio::test]
    async fn attaches_if_match_any_to_a_mutating_call_by_default() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = PreconditionedTransport::new(
            RecordingTransport {
                seen_headers: seen.clone(),
            },
            index_generated_policy(policy_json()).unwrap(),
        );
        transport
            .send(request("/pkg.v1.Svc/Update", None))
            .await
            .unwrap();
        let headers = seen.lock().unwrap();
        assert_eq!(headers[0].get("if-match").unwrap(), IF_MATCH_ANY);
    }

    #[tokio::test]
    async fn sends_no_if_match_on_a_no_side_effects_read() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = PreconditionedTransport::new(
            RecordingTransport {
                seen_headers: seen.clone(),
            },
            index_generated_policy(policy_json()).unwrap(),
        );
        transport
            .send(request("/pkg.v1.Svc/Get", None))
            .await
            .unwrap();
        assert!(seen.lock().unwrap()[0].get("if-match").is_none());
    }

    #[tokio::test]
    async fn never_overrides_a_caller_supplied_precondition() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = PreconditionedTransport::new(
            RecordingTransport {
                seen_headers: seen.clone(),
            },
            index_generated_policy(policy_json()).unwrap(),
        );
        transport
            .send(request("/pkg.v1.Svc/Update", Some("\"real-etag\"")))
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap()[0].get("if-match").unwrap(),
            "\"real-etag\""
        );
    }

    #[tokio::test]
    async fn leaves_an_unannotated_method_untouched() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let transport = PreconditionedTransport::new(
            RecordingTransport {
                seen_headers: seen.clone(),
            },
            HashMap::new(),
        );
        transport
            .send(request("/pkg.v1.Svc/Unknown", None))
            .await
            .unwrap();
        assert!(seen.lock().unwrap()[0].get("if-match").is_none());
    }

    /// Does its own I/O, so it visits itself.
    impl SendsThrough for RecordingTransport {
        fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
            visit(self);
        }
    }

    #[test]
    fn a_preconditioned_wrapper_reports_the_transport_it_sends_through() {
        let transport = PreconditionedTransport::new(
            RecordingTransport {
                seen_headers: Arc::default(),
            },
            HashMap::new(),
        );
        let mut seen = Vec::new();
        transport.sends_through(&mut |through| {
            let inner = through
                .downcast_ref::<RecordingTransport>()
                .expect("a recording transport");
            seen.push(std::ptr::from_ref(inner));
        });
        assert_eq!(seen, [std::ptr::from_ref(&transport.inner)]);
    }
}

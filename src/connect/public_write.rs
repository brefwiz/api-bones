// SPDX-License-Identifier: MIT
//! Calling `public_write` methods through a product's anonymous write lane.
//!
//! [`PublicWriteTransport`] wraps the transport an anonymous client sends
//! through and does everything the lane asks of a caller, from the generated
//! method policy (`connect-method-policy.json`): the lane path, the
//! idempotency key, the proof of work and the one retry a proof demand earns.
//! The functions beside it are the same rules for a binding whose host does
//! the HTTP itself.
//!
//! The proof is `public-write-proof: v1.<bucket>.<nonce>.<trap>`: SHA-256 over
//! `brefwiz.public_write.v1`, the RPC path with its leading slash, the
//! organization, the key and the decimal bucket (Unix time / 300), each
//! followed by a zero byte, then the nonce. `<trap>` is the honeypot and is
//! always sent empty.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use api_bones_rt::NoRandomSource;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport, full_body};
use http::header::{CONTENT_ENCODING, CONTENT_TYPE, ORIGIN};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use http_body::Body;
use http_body_util::{BodyExt as _, Either, Full, Limited};
use sha2::{Digest as _, Sha256};

use super::SendsThrough;
use super::precondition_client::{UnsupportedPolicySchema, check_policy_schema};

/// Request header carrying the proof of work.
pub const PROOF_HEADER: &str = "public-write-proof";
/// The error detail type by which the lane asks for a proof.
pub const PROOF_DETAIL_TYPE: &str = "envelope.v1.PublicWriteProofRequired";
/// The width of a proof's time bucket.
pub const BUCKET_SECONDS: u64 = 300;
/// Leading zero bits a `SUBMISSION` proof needs when the policy names none.
pub const SUBMISSION_DIFFICULTY_BITS: u32 = 18;
/// Leading zero bits a `SIGNAL` proof needs when the policy names none.
pub const SIGNAL_DIFFICULTY_BITS: u32 = 16;
/// The most work a policy or a lane's demand can make a caller do.
pub const MAX_DIFFICULTY_BITS: u32 = 24;

const PROOF_DOMAIN: &[u8] = b"brefwiz.public_write.v1";
/// The longest refusal body read to look for a proof demand.
const MAX_REFUSAL_BYTES: usize = 64 * 1024;

/// Headers a public write keeps: protocol negotiation, the language asked for,
/// the SDK's own name and `origin`. No bearer, cookie, proxy credential, CSRF
/// token, product header or forwarded-for chain travels.
const LANE_HEADERS: [&str; 7] = [
    "accept-encoding",
    "accept-language",
    "connect-protocol-version",
    "connect-timeout-ms",
    "content-type",
    "origin",
    "x-client-sdk",
];

/// A new idempotency key of 128 random bits, as unpadded base64url. Make one
/// per submission and keep it across retries.
///
/// # Errors
///
/// [`NoRandomSource`] when the host has no secure random source.
pub fn new_idempotency_key() -> Result<String, NoRandomSource> {
    let mut bytes = [0_u8; 16];
    api_bones_rt::fill_random(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The host's clock in Unix seconds.
#[must_use]
pub fn now_unix() -> u64 {
    api_bones_rt::system_now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// What a proof is bound to.
#[derive(Clone, Copy, Debug)]
pub struct Submission<'a> {
    /// The RPC path with its leading slash: `/<pkg>.<Service>/<Method>`.
    pub rpc: &'a str,
    /// The value of the request's organization field.
    pub organization: &'a str,
    /// The value of the request's idempotency key field.
    pub idempotency_key: &'a str,
}

fn proof_digest(submission: Submission<'_>, bucket: &str, nonce: [u8; 8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in [
        PROOF_DOMAIN,
        submission.rpc.as_bytes(),
        submission.organization.as_bytes(),
        submission.idempotency_key.as_bytes(),
        bucket.as_bytes(),
    ] {
        hash.update(part);
        hash.update([0]);
    }
    hash.update(nonce);
    hash.finalize().into()
}

fn leading_zero_bits(digest: &[u8]) -> u32 {
    let mut bits = 0;
    for byte in digest {
        bits += byte.leading_zeros();
        if *byte != 0 {
            break;
        }
    }
    bits
}

/// The [`PROOF_HEADER`] value for `submission` at `now_unix`. CPU-bound.
/// `None` when `difficulty_bits` is more than [`MAX_DIFFICULTY_BITS`].
#[must_use]
pub fn solve(submission: Submission<'_>, difficulty_bits: u32, now_unix: u64) -> Option<String> {
    if difficulty_bits > MAX_DIFFICULTY_BITS {
        return None;
    }
    let bucket = (now_unix / BUCKET_SECONDS).to_string();
    let nonce = (0..=u64::MAX).find(|nonce| {
        leading_zero_bits(&proof_digest(submission, &bucket, nonce.to_be_bytes()))
            >= difficulty_bits
    })?;
    let nonce = URL_SAFE_NO_PAD.encode(nonce.to_be_bytes());
    Some(format!("v1.{bucket}.{nonce}."))
}

/// The work and clock a lane's `failed_precondition` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofDemand {
    /// Leading zero bits the next proof needs.
    pub difficulty_bits: u32,
    /// The lane's clock, to solve against instead of the caller's.
    pub server_time_unix: u64,
}

/// The demand in an encoded [`PROOF_DETAIL_TYPE`] message, or `None` when it
/// does not decode or lacks a field.
#[must_use]
pub fn proof_demand_of_detail(value: &[u8]) -> Option<ProofDemand> {
    let mut fields = WireFields::new(value);
    let (mut difficulty_bits, mut server_time_unix) = (None, None);
    for field in &mut fields {
        match field {
            (1, WireValue::Varint(number)) => difficulty_bits = u32::try_from(number).ok(),
            (2, WireValue::Varint(number)) => server_time_unix = Some(number),
            _ => {}
        }
    }
    if !fields.complete() {
        return None;
    }
    Some(ProofDemand {
        difficulty_bits: difficulty_bits?,
        server_time_unix: server_time_unix?,
    })
}

/// The demand in a Connect error body, when it is the lane asking for a proof.
/// Any other refusal answers `None`.
#[must_use]
pub fn proof_demand(body: &[u8]) -> Option<ProofDemand> {
    let error: serde_json::Value = serde_json::from_slice(body).ok()?;
    if error.get("code")?.as_str()? != "failed_precondition" {
        return None;
    }
    let detail = error.get("details")?.as_array()?.iter().find(|detail| {
        detail.get("type").and_then(serde_json::Value::as_str) == Some(PROOF_DETAIL_TYPE)
    })?;
    let value = detail.get("value")?.as_str()?.trim_end_matches('=');
    proof_demand_of_detail(&STANDARD_NO_PAD.decode(value).ok()?)
}

enum WireValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

/// The top-level fields of an encoded protobuf message.
struct WireFields<'a> {
    rest: &'a [u8],
    broken: bool,
}

impl<'a> WireFields<'a> {
    fn new(message: &'a [u8]) -> Self {
        Self {
            rest: message,
            broken: false,
        }
    }

    /// Whether every byte was read as a field.
    fn complete(&self) -> bool {
        !self.broken && self.rest.is_empty()
    }

    fn varint(&mut self) -> Option<u64> {
        let mut number = 0_u64;
        for shift in (0..u64::BITS).step_by(7) {
            let (byte, rest) = self.rest.split_first()?;
            self.rest = rest;
            number |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.rest.split_at_checked(length)?;
        self.rest = rest;
        Some(taken)
    }

    fn field(&mut self) -> Option<(u64, WireValue<'a>)> {
        let tag = self.varint()?;
        let value = match tag & 7 {
            0 => WireValue::Varint(self.varint()?),
            1 => self.take(8).map(|_| WireValue::Fixed)?,
            2 => {
                let length = usize::try_from(self.varint()?).ok()?;
                WireValue::Bytes(self.take(length)?)
            }
            5 => self.take(4).map(|_| WireValue::Fixed)?,
            _ => return None,
        };
        Some((tag >> 3, value))
    }
}

impl<'a> Iterator for WireFields<'a> {
    type Item = (u64, WireValue<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.broken || self.rest.is_empty() {
            return None;
        }
        let field = self.field();
        self.broken = field.is_none();
        field
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StringField {
    name: String,
    json_name: String,
    number: u64,
}

fn string_field(value: &serde_json::Value) -> Option<StringField> {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(StringField {
        name: text("name")?,
        json_name: text("jsonName")?,
        number: value
            .get("number")
            .and_then(serde_json::Value::as_u64)
            .filter(|number| (1..=536_870_911).contains(number))?,
    })
}

/// What the generated policy declares for one `public_write` method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WritePolicy {
    organization: StringField,
    /// Absent on a `TOKEN_READ`, which is keyed by its status token.
    idempotency_key: Option<StringField>,
    difficulty_bits: u32,
}

impl WritePolicy {
    /// Leading zero bits of the proof the method is first sent with; 0 means
    /// it is sent without one.
    #[must_use]
    pub fn difficulty_bits(&self) -> u32 {
        self.difficulty_bits
    }

    /// The JSON name of the request field holding the organization.
    #[must_use]
    pub fn organization_json_name(&self) -> &str {
        &self.organization.json_name
    }

    /// The JSON name of the request field holding the idempotency key, or
    /// `None` when the method is keyless.
    #[must_use]
    pub fn idempotency_key_json_name(&self) -> Option<&str> {
        self.idempotency_key
            .as_ref()
            .map(|field| field.json_name.as_str())
    }
}

fn parse_method(entry: &serde_json::Value, declared: &serde_json::Value) -> Option<WritePolicy> {
    if entry.get("procedure")?.as_str()? != "unary" {
        return None;
    }
    let (default_bits, keyed) = match declared.get("kind")?.as_str()? {
        "SUBMISSION" => (SUBMISSION_DIFFICULTY_BITS, true),
        "SIGNAL" => (SIGNAL_DIFFICULTY_BITS, true),
        "TOKEN_READ" => (0, false),
        _ => return None,
    };
    let difficulty_bits = match declared.get("difficultyBits") {
        None => default_bits,
        Some(value) => u32::try_from(value.as_u64()?)
            .ok()
            .filter(|bits| *bits <= MAX_DIFFICULTY_BITS)?,
    };
    let idempotency_key = match declared.get("idempotencyKeyField") {
        Some(value) if keyed => Some(string_field(value)?),
        None if !keyed => None,
        _ => return None,
    };
    Some(WritePolicy {
        organization: string_field(declared.get("orgField")?)?,
        idempotency_key,
        difficulty_bits,
    })
}

/// Index the methods the generated policy declares `publicWrite`, by RPC.
///
/// Fails closed to an empty map on a malformed or duplicated declaration, an
/// unknown kind, or a difficulty above [`MAX_DIFFICULTY_BITS`].
///
/// # Errors
///
/// [`UnsupportedPolicySchema`] when the document's `schemaVersion` is missing
/// or unknown.
pub fn index_public_write_policy(
    json: &str,
) -> Result<HashMap<String, WritePolicy>, UnsupportedPolicySchema> {
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(json) else {
        return Ok(HashMap::new());
    };
    check_policy_schema(&doc)?;
    let Some(methods) = doc.get("methods").and_then(serde_json::Value::as_array) else {
        return Ok(HashMap::new());
    };
    let mut seen = std::collections::HashSet::new();
    let mut index = HashMap::new();
    for entry in methods {
        let Some(rpc) = entry
            .get("rpc")
            .and_then(serde_json::Value::as_str)
            .filter(|rpc| rpc.starts_with('/') && seen.insert(*rpc))
        else {
            return Ok(HashMap::new());
        };
        let Some(declared) = entry.get("publicWrite") else {
            continue;
        };
        let Some(policy) = parse_method(entry, declared) else {
            return Ok(HashMap::new());
        };
        index.insert(rpc.to_owned(), policy);
    }
    Ok(index)
}

/// The origin given to [`PublicWriteTransport`] is not a canonical `https` origin.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{origin}` is not an https origin (`https://host` or `https://host:port`)")]
pub struct InvalidOrigin {
    origin: String,
}

fn https_origin(origin: &str) -> Result<HeaderValue, InvalidOrigin> {
    let invalid = || InvalidOrigin {
        origin: origin.to_owned(),
    };
    let uri: Uri = origin.parse().map_err(|_| invalid())?;
    let authority = uri.authority().ok_or_else(invalid)?;
    if authority.as_str().contains('@') || origin != format!("https://{authority}") {
        return Err(invalid());
    }
    HeaderValue::from_str(origin).map_err(|_| invalid())
}

#[derive(Clone, Copy)]
enum Encoding {
    Proto,
    Json,
}

fn invalid_argument(message: impl Into<String>) -> ConnectError {
    ConnectError::invalid_argument(message.into())
}

/// The request message with its idempotency key present, and the values a
/// proof is bound to.
struct Prepared {
    body: Bytes,
    organization: String,
    idempotency_key: String,
}

fn proto_string(body: &[u8], field: &StringField) -> Result<String, ConnectError> {
    let mut fields = WireFields::new(body);
    let mut found = String::new();
    for (number, value) in &mut fields {
        if let WireValue::Bytes(bytes) = value
            && number == field.number
        {
            std::str::from_utf8(bytes)
                .map_err(|_| invalid_argument(format!("{} is not UTF-8", field.name)))?
                .clone_into(&mut found);
        }
    }
    if !fields.complete() {
        return Err(invalid_argument("the request is not a protobuf message"));
    }
    Ok(found)
}

fn push_varint(out: &mut Vec<u8>, mut number: u64) {
    loop {
        let byte = u8::try_from(number & 0x7f).unwrap_or_default();
        number >>= 7;
        if number == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn mint() -> Result<String, ConnectError> {
    new_idempotency_key().map_err(|error| ConnectError::internal(error.to_string()))
}

fn prepare_proto(body: Bytes, policy: &WritePolicy) -> Result<Prepared, ConnectError> {
    let organization = proto_string(&body, &policy.organization)?;
    let Some(field) = &policy.idempotency_key else {
        return Ok(Prepared {
            body,
            organization,
            idempotency_key: String::new(),
        });
    };
    let mut idempotency_key = proto_string(&body, field)?;
    let mut body = body;
    if idempotency_key.is_empty() {
        idempotency_key = mint()?;
        // A later occurrence of a scalar field wins, so appending sets it.
        let mut keyed = body.to_vec();
        push_varint(&mut keyed, field.number << 3 | 2);
        push_varint(&mut keyed, idempotency_key.len() as u64);
        keyed.extend_from_slice(idempotency_key.as_bytes());
        body = keyed.into();
    }
    Ok(Prepared {
        body,
        organization,
        idempotency_key,
    })
}

fn json_string(
    message: &serde_json::Map<String, serde_json::Value>,
    field: &StringField,
) -> Result<String, ConnectError> {
    match message
        .get(&field.json_name)
        .or_else(|| message.get(&field.name))
    {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(serde_json::Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(invalid_argument(format!("{} is not a string", field.name))),
    }
}

fn prepare_json(body: Bytes, policy: &WritePolicy) -> Result<Prepared, ConnectError> {
    let mut message: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&body)
        .map_err(|_| invalid_argument("the request is not a JSON message"))?;
    let organization = json_string(&message, &policy.organization)?;
    let Some(field) = &policy.idempotency_key else {
        return Ok(Prepared {
            body,
            organization,
            idempotency_key: String::new(),
        });
    };
    let mut idempotency_key = json_string(&message, field)?;
    let mut body = body;
    if idempotency_key.is_empty() {
        idempotency_key = mint()?;
        message.remove(&field.name);
        message.insert(field.json_name.clone(), idempotency_key.clone().into());
        body = serde_json::Value::Object(message).to_string().into();
    }
    Ok(Prepared {
        body,
        organization,
        idempotency_key,
    })
}

fn unary_encoding(headers: &HeaderMap) -> Option<Encoding> {
    let value = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    let essence = value.split(';').next().unwrap_or("").trim();
    match essence.to_ascii_lowercase().as_str() {
        "application/proto" => Some(Encoding::Proto),
        "application/json" => Some(Encoding::Json),
        _ => None,
    }
}

async fn solve_off_executor(
    rpc: &str,
    prepared: &Prepared,
    difficulty_bits: u32,
    now_unix: u64,
) -> Option<String> {
    let (rpc, organization, key) = (
        rpc.to_owned(),
        prepared.organization.clone(),
        prepared.idempotency_key.clone(),
    );
    let work = move || {
        let submission = Submission {
            rpc: &rpc,
            organization: &organization,
            idempotency_key: &key,
        };
        solve(submission, difficulty_bits, now_unix)
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        return runtime.spawn_blocking(work).await.ok().flatten();
    }
    work()
}

/// A [`ClientTransport`] for the `public_write` methods of a product, over its
/// anonymous write lane.
///
/// A unary call to a method the policy declares `publicWrite` is posted to
/// `/public<mount>/pkg.Service/Method`, keeping only protocol headers and
/// `origin`. An empty idempotency key field is filled with a new key; a key the
/// caller set is kept, so the caller's own retries replay one submission. When
/// the lane answers with a [`PROOF_DETAIL_TYPE`] refusal, the call is sent once
/// more with a proof against the lane's clock and difficulty and the same key.
/// Nothing else is retried: every other answer comes back as sent, except a 400
/// or 412 whose body cannot be read in full within 64 KiB. Such a body is read
/// to look for a proof demand, and the call fails with `unavailable`.
///
/// A call the policy does not declare `publicWrite` is refused with
/// `invalid_argument` and nothing is sent.
///
/// `lane` must hold no credential of any kind: no default headers, no cookie
/// jar and no client certificate.
#[derive(Clone)]
pub struct PublicWriteTransport<T> {
    lane: T,
    policy: Arc<HashMap<String, WritePolicy>>,
    origin: Option<HeaderValue>,
}

impl<T> PublicWriteTransport<T> {
    /// Send public writes per `policy` (see [`index_public_write_policy`])
    /// through `lane`, as the site `origin` names. The lane serves only a
    /// request with an `https` `Origin`, and nothing outside a browser sets one.
    ///
    /// # Errors
    ///
    /// [`InvalidOrigin`] when `origin` is not `https://host` or
    /// `https://host:port`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        lane: T,
        policy: HashMap<String, WritePolicy>,
        origin: &str,
    ) -> Result<Self, InvalidOrigin> {
        Ok(Self {
            lane,
            policy: Arc::new(policy),
            origin: Some(https_origin(origin)?),
        })
    }

    /// Send public writes per `policy` (see [`index_public_write_policy`])
    /// through `lane`. A browser names the page's origin itself.
    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub fn new(lane: T, policy: HashMap<String, WritePolicy>) -> Self {
        Self {
            lane,
            policy: Arc::new(policy),
            origin: None,
        }
    }

    /// The same transport naming `origin`, for a wasm host that is not a
    /// browser and so sets no `Origin` of its own.
    ///
    /// # Errors
    ///
    /// [`InvalidOrigin`] when `origin` is not `https://host` or
    /// `https://host:port`.
    #[cfg(target_arch = "wasm32")]
    pub fn with_origin(mut self, origin: &str) -> Result<Self, InvalidOrigin> {
        self.origin = Some(https_origin(origin)?);
        Ok(self)
    }
}

impl<T: SendsThrough> SendsThrough for PublicWriteTransport<T> {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        self.lane.sends_through(visit);
    }
}

type Answer<T> = Response<Either<<T as ClientTransport>::ResponseBody, Full<Bytes>>>;

async fn send_write<T>(
    transport: PublicWriteTransport<T>,
    request: Request<ClientBody>,
) -> Result<Answer<T>, T::Error>
where
    T: ClientTransport,
    T::Error: From<ConnectError>,
    <T::ResponseBody as Body>::Error: Into<Box<dyn StdError + Send + Sync>>,
{
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let split = path
        .rfind('/')
        .and_then(|method_at| path[..method_at].rfind('/'))
        .map(|service_at| path.split_at(service_at));
    let Some((mount, rpc, policy)) = split.and_then(|(mount, rpc)| {
        let policy = transport.policy.get(rpc)?;
        Some((mount, rpc, policy))
    }) else {
        return Err(invalid_argument(format!("{path} is not a public_write method")).into());
    };
    let encoding = unary_encoding(&parts.headers)
        .filter(|_| parts.method == Method::POST)
        .ok_or_else(|| invalid_argument("a public_write method is a unary POST"))?;
    if parts
        .headers
        .get(CONTENT_ENCODING)
        .is_some_and(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(invalid_argument("the public write lane takes no compressed request").into());
    }
    let payload = body.collect().await.map_err(T::Error::from)?.to_bytes();
    let prepared = match encoding {
        Encoding::Proto => prepare_proto(payload, policy)?,
        Encoding::Json => prepare_json(payload, policy)?,
    };
    if prepared.organization.is_empty() {
        return Err(invalid_argument(format!("{} is required", policy.organization.name)).into());
    }

    let mut headers = HeaderMap::new();
    for name in LANE_HEADERS {
        for value in parts.headers.get_all(name) {
            headers.append(HeaderName::from_static(name), value.clone());
        }
    }
    if let Some(origin) = &transport.origin {
        headers.insert(ORIGIN, origin.clone());
    }
    parts.headers = headers;
    let mut uri = parts.uri.clone().into_parts();
    uri.path_and_query = Some(
        format!("/public{mount}{rpc}")
            .parse()
            .map_err(|_| invalid_argument("the request path is not a URI path"))?,
    );
    parts.uri = Uri::from_parts(uri).map_err(|error| invalid_argument(error.to_string()))?;

    let attempt = |proof: Option<String>| {
        let mut parts = parts.clone();
        if let Some(value) = proof.and_then(|proof| HeaderValue::from_str(&proof).ok()) {
            parts.headers.insert(PROOF_HEADER, value);
        }
        let request = Request::from_parts(parts, full_body(prepared.body.clone()));
        transport.lane.send(request)
    };

    let proof = if policy.difficulty_bits == 0 {
        None
    } else {
        solve_off_executor(rpc, &prepared, policy.difficulty_bits, now_unix()).await
    };
    let answer = attempt(proof).await?;
    if !matches!(
        answer.status(),
        StatusCode::BAD_REQUEST | StatusCode::PRECONDITION_FAILED
    ) {
        return Ok(answer.map(Either::Left));
    }
    let (head, body) = answer.into_parts();
    let refusal = Limited::new(body, MAX_REFUSAL_BYTES)
        .collect()
        .await
        .map_err(|error| {
            ConnectError::unavailable(format!("the refusal could not be read: {error}"))
        })?
        .to_bytes();
    let refused = Response::from_parts(head, Either::Right(Full::new(refusal.clone())));
    let Some(demand) = proof_demand(&refusal) else {
        return Ok(refused);
    };
    match solve_off_executor(
        rpc,
        &prepared,
        demand.difficulty_bits,
        demand.server_time_unix,
    )
    .await
    {
        Some(proof) => Ok(attempt(Some(proof)).await?.map(Either::Left)),
        None => Ok(refused),
    }
}

impl<T> ClientTransport for PublicWriteTransport<T>
where
    T: ClientTransport,
    T::Error: From<ConnectError>,
    <T::ResponseBody as Body>::Error: Into<Box<dyn StdError + Send + Sync>>,
{
    type ResponseBody = Either<T::ResponseBody, Full<Bytes>>;
    type Error = T::Error;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        Box::pin(send_write(self.clone(), request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUBMISSION: Submission<'_> = Submission {
        rpc: "/x.v1.Public/Book",
        organization: "org",
        idempotency_key: "AAAAAAAAAAAAAAAAAAAAAA",
    };

    #[test]
    fn proofs_match_the_shared_vectors() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("testdata/public_write_proof_vectors.json")).unwrap();
        let vectors = vectors.as_array().unwrap();
        assert_eq!(vectors.len(), 2);
        for vector in vectors {
            let text = |key: &str| vector[key].as_str().unwrap();
            let submission = Submission {
                rpc: text("rpc"),
                organization: text("organization"),
                idempotency_key: text("idempotencyKey"),
            };
            let bits = u32::try_from(vector["difficultyBits"].as_u64().unwrap()).unwrap();
            let now = vector["nowUnix"].as_u64().unwrap();
            assert_eq!(
                solve(submission, bits, now).as_deref(),
                Some(text("header"))
            );
        }
    }

    #[test]
    fn a_key_is_128_bits_of_base64url_and_fresh() {
        let key = new_idempotency_key().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(&key).unwrap().len(), 16);
        assert_ne!(key, new_idempotency_key().unwrap());
    }

    #[test]
    fn excessive_work_is_not_done() {
        assert_eq!(solve(SUBMISSION, MAX_DIFFICULTY_BITS + 1, 600), None);
    }

    fn refusal(code: &str, kind: &str, value: &[u8]) -> Vec<u8> {
        serde_json::json!({
            "code": code,
            "details": [{"type": kind, "value": STANDARD_NO_PAD.encode(value)}],
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn only_a_proof_detail_on_failed_precondition_is_a_demand() {
        let detail = [0x08, 8, 0x10, 0xd8, 0x04, 0x18, 0xac, 0x02];
        assert_eq!(
            proof_demand(&refusal("failed_precondition", PROOF_DETAIL_TYPE, &detail)),
            Some(ProofDemand {
                difficulty_bits: 8,
                server_time_unix: 600
            })
        );
        for body in [
            refusal("resource_exhausted", PROOF_DETAIL_TYPE, &detail),
            refusal("failed_precondition", "other.v1.Detail", &detail),
            refusal("failed_precondition", PROOF_DETAIL_TYPE, &[0x08, 8]),
            refusal("failed_precondition", PROOF_DETAIL_TYPE, &[0x08, 0x80]),
            b"not json".to_vec(),
        ] {
            assert_eq!(proof_demand(&body), None);
        }
    }

    fn policy(write: &str) -> usize {
        let json = format!(
            r#"{{"schemaVersion":3,"methods":[{{"rpc":"/x.v1.Public/Book","procedure":"unary","publicWrite":{write}}}]}}"#
        );
        index_public_write_policy(&json).unwrap().len()
    }

    #[test]
    fn a_contradictory_declaration_grants_nothing() {
        let org = r#""orgField":{"name":"org_id","jsonName":"orgId","number":1}"#;
        let key = r#""idempotencyKeyField":{"name":"key","jsonName":"key","number":2}"#;
        assert_eq!(
            policy(&format!(r#"{{"kind":"SUBMISSION",{org},{key}}}"#)),
            1
        );
        assert_eq!(policy(&format!(r#"{{"kind":"TOKEN_READ",{org}}}"#)), 1);
        for write in [
            format!(r#"{{"kind":"UNSPECIFIED",{org},{key}}}"#),
            format!(r#"{{"kind":"SUBMISSION",{org}}}"#),
            format!(r#"{{"kind":"TOKEN_READ",{org},{key}}}"#),
            format!(r#"{{"kind":"SIGNAL",{key}}}"#),
            format!(r#"{{"kind":"SIGNAL",{org},{key},"difficultyBits":25}}"#),
            format!(r#"{{"kind":"SIGNAL",{org},{key},"difficultyBits":"16"}}"#),
        ] {
            assert_eq!(policy(&write), 0, "{write}");
        }
    }

    #[test]
    fn a_policy_names_its_request_fields() {
        let index = index_public_write_policy(
            r#"{"schemaVersion":3,"methods":[
                {"rpc":"/x.v1.Public/Book","procedure":"unary","publicWrite":{"kind":"SIGNAL",
                  "orgField":{"name":"org_id","jsonName":"orgId","number":1},
                  "idempotencyKeyField":{"name":"request_key","jsonName":"requestKey","number":2}}},
                {"rpc":"/x.v1.Public/Status","procedure":"unary","publicWrite":{"kind":"TOKEN_READ",
                  "orgField":{"name":"tenant","jsonName":"tenantId","number":1}}}
            ]}"#,
        )
        .unwrap();
        let book = &index["/x.v1.Public/Book"];
        assert_eq!(book.organization_json_name(), "orgId");
        assert_eq!(book.idempotency_key_json_name(), Some("requestKey"));
        let status = &index["/x.v1.Public/Status"];
        assert_eq!(status.organization_json_name(), "tenantId");
        assert_eq!(status.idempotency_key_json_name(), None);
    }

    #[test]
    fn an_unknown_schema_is_refused() {
        assert!(index_public_write_policy(r#"{"methods":[]}"#).is_err());
    }

    #[test]
    fn only_a_bare_https_origin_is_an_origin() {
        assert!(https_origin("https://book.example").is_ok());
        assert!(https_origin("https://book.example:8443").is_ok());
        for origin in [
            "http://book.example",
            "https://book.example/",
            "https://book.example/path",
            "https://user@book.example",
            "book.example",
            "",
        ] {
            assert!(https_origin(origin).is_err(), "{origin}");
        }
    }
}

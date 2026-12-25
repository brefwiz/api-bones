// SPDX-License-Identifier: MIT
//! Raw calls: a `bones.sdk.v1.CallEnvelope` names the RPC, the message stays
//! the caller's bytes, proto or JSON, and is neither decoded nor re-encoded.
//!
//! A raw call runs under the call helper as a Layer 2 call does, with one
//! difference: it has no budget of its own. Without a `timeout` it is
//! unlimited; with one, the timeout bounds the whole call, a stream included,
//! and is stated to the server.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use api_bones::connect::Idempotency;
use api_bones_batch::CREDENTIAL_HEADERS;
#[cfg(target_arch = "wasm32")]
use api_bones_transport::HostFetch;
use api_bones_transport::HttpTransport;
use buffa::{DecodeContext, DecodeError, EncodeSink, Message, MessageView, SizeCache};
use bytes::{Buf, Bytes};
use connectrpc::client::{
    BoxFuture, ClientBody, ClientConfig, ClientTransport, call_server_stream, call_unary,
};
use connectrpc::{CodecFormat, ConnectError, Protocol, Spec, StreamType};
use futures_util::stream;
use http::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use http::{Request, Response, StatusCode};

mod batch;
mod group;
mod lane;
mod list;
mod merge;
mod split;

pub use batch::BatchShape;
pub use group::{GroupShape, RawGroup};
pub use list::ListShape;
pub use merge::MergeShape;

use api_bones_batch::Wire;

use super::abort::AbortFlag;
use super::attempt::Attempt;
use super::{Call, CallEnv};
use crate::boundary::pb;
use crate::error::Error;
use crate::handle::Stream;

/// How the caller's body is encoded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RawCodec {
    #[default]
    Proto,
    Json,
}

/// The wire protocol of a raw call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RawProtocol {
    #[default]
    Connect,
    GrpcWeb,
}

/// The inputs of one raw call beside its envelope and body.
#[derive(Debug, Clone, Default)]
pub struct RawOptions {
    pub codec: RawCodec,
    pub protocol: RawProtocol,
    /// `None` is unlimited.
    pub timeout: Option<Duration>,
    pub abort: Option<AbortFlag>,
    /// The `fetch` the call is sent with in place of `globalThis.fetch`.
    #[cfg(target_arch = "wasm32")]
    pub fetch: Option<HostFetch>,
}

/// What a unary raw call answers.
#[derive(Debug, Clone)]
pub struct RawResponse {
    /// The response message, as it arrived.
    pub body: Bytes,
    pub headers: HeaderMap,
    pub trailers: HeaderMap,
}

impl RawResponse {
    /// The headers and trailers as an encoded `bones.sdk.v1.CallMetadata`.
    #[must_use]
    pub fn metadata(&self) -> Vec<u8> {
        encode_metadata(&self.headers, &self.trailers)
    }
}

/// A server stream of raw messages.
#[derive(Debug)]
pub struct RawStream {
    items: Stream<Bytes>,
    head: Arc<Mutex<HeaderMap>>,
    trailers: Arc<Mutex<HeaderMap>>,
}

impl RawStream {
    /// The next message; `None` once the stream ended.
    ///
    /// # Errors
    /// The stream's failure.
    pub async fn next(&self) -> Result<Option<Bytes>, Error> {
        self.items.next().await
    }

    pub fn cancel(&self) {
        self.items.cancel();
    }

    /// The traceparent of the stream's span.
    #[must_use]
    pub fn span(&self) -> Option<String> {
        self.items.span()
    }

    /// The response headers, as an encoded `bones.sdk.v1.CallMetadata`.
    #[must_use]
    pub fn head(&self) -> Vec<u8> {
        encode_metadata(&held(&self.head), &HeaderMap::new())
    }

    /// The trailers, as an encoded `bones.sdk.v1.CallMetadata`; empty until the
    /// stream ended.
    #[must_use]
    pub fn trailers(&self) -> Vec<u8> {
        encode_metadata(&HeaderMap::new(), &held(&self.trailers))
    }
}

/// The session raw calls are made as: one env bound to one service origin.
#[derive(Debug, Clone)]
pub struct RawClient {
    env: CallEnv,
    config: ClientConfig,
    transport: HttpTransport,
    /// The batch engine, sending through the call helper.
    wire: Arc<Wire<lane::CallLane>>,
    /// The Gets waiting to be sent together.
    coalescers: merge::Coalescers,
}

impl RawClient {
    /// `env` calling the service at `base_url` over the shared connections of
    /// its origin.
    ///
    /// # Errors
    /// As [`CallEnv::at`].
    pub fn new(env: &CallEnv, base_url: &str) -> Result<Self, Error> {
        let (config, env) = env.at(base_url)?;
        let transport = crate::shared_transport(config.base_uri())?;
        Ok(Self {
            env,
            config,
            transport,
            wire: Arc::new(Wire::over(lane::CallLane)),
            coalescers: merge::Coalescers::default(),
        })
    }

    /// The same client over `transport`. Its Gets are not merged with those of
    /// the client it was cloned from.
    #[must_use]
    pub fn over(mut self, transport: HttpTransport) -> Self {
        self.transport = transport;
        // A merged request is sent over one transport, which its key does not name.
        self.coalescers = merge::Coalescers::default();
        self
    }

    /// One request, one response.
    ///
    /// # Errors
    /// `invalid_argument` for an envelope that does not decode, names no RPC or
    /// carries a refused header; otherwise as a Layer 2 unary call.
    pub async fn unary(
        &self,
        envelope: &[u8],
        body: Bytes,
        options: RawOptions,
    ) -> Result<RawResponse, Error> {
        let (call, idempotency, send) = self.planned(envelope, body, options)?;
        call.unary(idempotency, move |attempt| {
            let send = send.clone();
            async move { send.unary(attempt).await }
        })
        .await
    }

    /// A server stream.
    ///
    /// # Errors
    /// As [`RawClient::unary`], for the open.
    pub async fn stream(
        &self,
        envelope: &[u8],
        body: Bytes,
        options: RawOptions,
    ) -> Result<RawStream, Error> {
        let (call, idempotency, send) = self.planned(envelope, body, options)?;
        let head = Arc::new(Mutex::new(HeaderMap::new()));
        let trailers = Arc::new(Mutex::new(HeaderMap::new()));
        let (opened, ended) = (Arc::clone(&head), Arc::clone(&trailers));
        let items = call
            .stream(idempotency, move |attempt| {
                let (send, head, trailers) =
                    (send.clone(), Arc::clone(&opened), Arc::clone(&ended));
                async move { send.stream(attempt, head, trailers).await }
            })
            .await?;
        Ok(RawStream {
            items,
            head,
            trailers,
        })
    }

    /// The call an envelope describes, validated before anything is sent.
    fn planned(
        &self,
        envelope: &[u8],
        body: Bytes,
        options: RawOptions,
    ) -> Result<(Call, Idempotency, Sending), Error> {
        let envelope = pb::CallEnvelope::decode_from_slice(envelope)
            .map_err(|_| Error::invalid_argument("the envelope is not a CallEnvelope"))?;
        let rpc = interned(&envelope.service, &envelope.method)?;
        let headers = caller_headers(&envelope.headers)?;
        let idempotency = idempotency_of(&envelope);
        let protocol = match options.protocol {
            RawProtocol::Connect => Protocol::Connect,
            RawProtocol::GrpcWeb => Protocol::GrpcWeb,
        };
        let mut call = self
            .env
            .call(rpc.service, rpc.method)
            .bounded_by(options.timeout);
        if let Some(abort) = options.abort {
            call = call.with_abort(abort);
        }
        let send = Sending {
            // Always proto to connectrpc: the body is never read, and `Coded`
            // restates the content type of a JSON call.
            config: self
                .config
                .clone()
                .with_protocol(protocol)
                .with_codec_format(CodecFormat::Proto),
            transport: self.transport.clone(),
            procedure: rpc.procedure,
            headers,
            body,
            json: options.codec == RawCodec::Json,
            #[cfg(target_arch = "wasm32")]
            fetch: options.fetch,
        };
        Ok((call, idempotency, send))
    }
}

/// What every attempt of one raw call sends.
#[derive(Clone)]
struct Sending {
    config: ClientConfig,
    transport: HttpTransport,
    procedure: &'static str,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Bytes,
    json: bool,
    #[cfg(target_arch = "wasm32")]
    fetch: Option<HostFetch>,
}

type Frames = api_bones_rt::BoxStream<'static, Result<Bytes, ConnectError>>;

impl Sending {
    fn prepared(
        &self,
        attempt: &Attempt,
    ) -> Result<
        (
            Coded<super::attempt::WithCall<HttpTransport>>,
            connectrpc::client::CallOptions,
        ),
        ConnectError,
    > {
        #[cfg(target_arch = "wasm32")]
        let attempt = &attempt.clone().fetching(self.fetch.clone());
        let mut options = attempt.options()?;
        for (name, value) in &self.headers {
            options = options.with_header(name.clone(), value.clone());
        }
        let transport = Coded {
            inner: attempt.transport(self.transport.clone()),
            json: self.json,
        };
        Ok((transport, options))
    }

    async fn unary(&self, attempt: Attempt) -> Result<RawResponse, ConnectError> {
        let (transport, options) = self.prepared(&attempt)?;
        let (headers, body, trailers) = call_unary::<_, Opaque, OpaqueView<'static>>(
            &transport,
            &self.config,
            Spec::client(self.procedure, StreamType::Unary),
            Opaque(self.body.clone()),
            options,
        )
        .await?
        .into_parts();
        Ok(RawResponse {
            body: body.into_bytes(),
            headers,
            trailers,
        })
    }

    async fn stream(
        &self,
        attempt: Attempt,
        head: Arc<Mutex<HeaderMap>>,
        trailers: Arc<Mutex<HeaderMap>>,
    ) -> Result<Frames, ConnectError> {
        let (transport, options) = self.prepared(&attempt)?;
        let opened = call_server_stream::<_, Opaque, OpaqueView<'static>>(
            &transport,
            &self.config,
            Spec::client(self.procedure, StreamType::ServerStream),
            Opaque(self.body.clone()),
            options,
        )
        .await?;
        hold(&head, opened.headers().clone());
        let frames = stream::unfold(Some(opened), move |state| {
            let trailers = Arc::clone(&trailers);
            async move {
                let mut open = state?;
                let next = open.message::<Opaque>().await;
                if !matches!(next, Ok(Some(_))) {
                    if let Some(sent) = open.trailers() {
                        hold(&trailers, sent.clone());
                    }
                }
                match next {
                    Ok(Some(message)) => Some((Ok(message.bytes().clone()), Some(open))),
                    Ok(None) => None,
                    Err(error) => Some((Err(error), None)),
                }
            }
        });
        Ok(Box::pin(frames))
    }
}

fn held(cell: &Mutex<HeaderMap>) -> HeaderMap {
    cell.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn hold(cell: &Mutex<HeaderMap>, headers: HeaderMap) {
    *cell.lock().unwrap_or_else(PoisonError::into_inner) = headers;
}

fn encode_metadata(headers: &HeaderMap, trailers: &HeaderMap) -> Vec<u8> {
    let listed = |map: &HeaderMap| {
        map.iter()
            .map(|(name, value)| pb::CallHeader {
                name: name.as_str().to_owned(),
                value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
                ..Default::default()
            })
            .collect()
    };
    pb::CallMetadata {
        headers: listed(headers),
        trailers: listed(trailers),
        ..Default::default()
    }
    .encode_to_vec()
}

/// Unspecified reads as not retry-safe.
fn idempotency_of(envelope: &pb::CallEnvelope) -> Idempotency {
    use pb::call_envelope::Idempotency as Stated;
    match envelope.idempotency.as_known() {
        Some(Stated::IDEMPOTENCY_NO_SIDE_EFFECTS) => Idempotency::NoSideEffects,
        Some(Stated::IDEMPOTENCY_IDEMPOTENT) => Idempotency::Idempotent,
        _ => Idempotency::Unspecified,
    }
}

/// Header names, beside the `connect-` and `grpc-` families and the
/// credential headers, that a caller may not state: framing, the session's own
/// credential, and the trace the call writes.
const REFUSED: [&str; 17] = [
    "accept",
    "accept-encoding",
    "connection",
    "content-encoding",
    "content-length",
    "content-type",
    "cookie",
    "host",
    "keep-alive",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "x-csrf-token",
    "traceparent",
    "tracestate",
    "baggage",
];

/// The caller's headers as HTTP, refused with `invalid_argument` when one is
/// malformed or not the caller's to state. The session is the only source of a
/// credential.
fn caller_headers(stated: &[pb::CallHeader]) -> Result<Vec<(HeaderName, HeaderValue)>, Error> {
    stated
        .iter()
        .map(|header| {
            let name = HeaderName::from_bytes(header.name.as_bytes())
                .map_err(|_| Error::invalid_argument("invalid header name"))?;
            let low = name.as_str();
            if REFUSED.contains(&low)
                || CREDENTIAL_HEADERS.contains(&low)
                || low.starts_with("connect-")
                || low.starts_with("grpc-")
            {
                return Err(Error::invalid_argument(format!(
                    "the caller may not state the {low} header"
                )));
            }
            let value = HeaderValue::from_str(&header.value)
                .map_err(|_| Error::invalid_argument("invalid header value"))?;
            Ok((name, value))
        })
        .collect()
}

/// One RPC's names, kept for the life of the process: `Spec` and the call's
/// route hold `&'static str`.
#[derive(Clone, Copy)]
struct Rpc {
    service: &'static str,
    method: &'static str,
    procedure: &'static str,
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_')
}

/// `service` and `method`, validated, interned once per distinct procedure.
fn interned(service: &str, method: &str) -> Result<Rpc, Error> {
    static NAMES: LazyLock<Mutex<HashMap<String, Rpc>>> = LazyLock::new(Mutex::default);
    if !(service.split('.').all(identifier) && identifier(method)) {
        return Err(Error::invalid_argument(
            "the envelope names no package.Service and Method",
        ));
    }
    let procedure = format!("/{service}/{method}");
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(rpc) = names.get(&procedure) {
        return Ok(*rpc);
    }
    let leaked: &'static str = Box::leak(procedure.clone().into_boxed_str());
    let rpc = Rpc {
        service: &leaked[1..=service.len()],
        method: &leaked[service.len() + 2..],
        procedure: leaked,
    };
    names.insert(procedure, rpc);
    Ok(rpc)
}

/// Restates the content type of a JSON call: connectrpc speaks proto, which
/// passes the body through untouched, so the request says `json` and a 200
/// answer is read back as `proto`. It wraps outside `WithCall`, which checks
/// the type of the transport inside it.
#[derive(Clone)]
struct Coded<T> {
    inner: T,
    json: bool,
}

fn restate(headers: &mut HeaderMap, from: &str, to: &str) {
    let Some(stated) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return;
    };
    let restated = if stated.contains(from) {
        stated.replacen(from, to, 1)
    } else if stated == "application/grpc-web" {
        format!("{stated}+{to}")
    } else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(&restated) {
        headers.insert(CONTENT_TYPE, value);
    }
}

impl<T: ClientTransport> ClientTransport for Coded<T> {
    type ResponseBody = T::ResponseBody;
    type Error = T::Error;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        let json = self.json;
        if json {
            restate(request.headers_mut(), "proto", "json");
        }
        let sent = self.inner.send(request);
        Box::pin(async move {
            sent.await.map(|mut response| {
                if json && response.status() == StatusCode::OK {
                    restate(response.headers_mut(), "json", "proto");
                }
                response
            })
        })
    }
}

/// A message body that is only bytes: written as it is and read as it arrived.
#[derive(Debug, Clone, Default, PartialEq)]
struct Opaque(Bytes);

impl buffa::DefaultInstance for Opaque {
    fn default_instance() -> &'static Self {
        static EMPTY: LazyLock<Opaque> = LazyLock::new(Opaque::default);
        &EMPTY
    }
}

impl Message for Opaque {
    fn compute_size(&self, _: &mut SizeCache) -> u32 {
        // Past `u32` the encoder's own size limit refuses it.
        u32::try_from(self.0.len()).unwrap_or(u32::MAX)
    }

    fn write_to(&self, _: &mut SizeCache, buf: &mut impl EncodeSink) {
        buf.put_slice(&self.0);
    }

    fn merge_field(
        &mut self,
        tag: buffa::encoding::Tag,
        buf: &mut impl Buf,
        _: DecodeContext<'_>,
    ) -> Result<(), DecodeError> {
        // Never reached: the bytes are read through the view, never decoded.
        buffa::encoding::skip_field(tag, buf)
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// The view decodes nothing: `OwnedView` keeps the bytes it was made from.
#[derive(Debug, Clone, Default)]
struct OpaqueView<'a>(&'a [u8]);

impl<'a> MessageView<'a> for OpaqueView<'a> {
    type Owned = Opaque;

    fn decode_view(buf: &'a [u8]) -> Result<Self, DecodeError> {
        Ok(Self(buf))
    }

    fn merge_view_field(
        &mut self,
        _: buffa::encoding::Tag,
        _: &'a [u8],
        before_tag: &'a [u8],
        _: DecodeContext<'_>,
    ) -> Result<&'a [u8], DecodeError> {
        self.0 = before_tag;
        Ok(&[])
    }

    fn to_owned_message(&self) -> Result<Opaque, DecodeError> {
        Ok(Opaque(Bytes::copy_from_slice(self.0)))
    }
}

struct OpaqueHandle(buffa::view::OwnedView<OpaqueView<'static>>);

impl From<buffa::view::OwnedView<OpaqueView<'static>>> for OpaqueHandle {
    fn from(view: buffa::view::OwnedView<OpaqueView<'static>>) -> Self {
        Self(view)
    }
}

impl AsRef<buffa::view::OwnedView<OpaqueView<'static>>> for OpaqueHandle {
    fn as_ref(&self) -> &buffa::view::OwnedView<OpaqueView<'static>> {
        &self.0
    }
}

impl buffa::view::HasMessageView for Opaque {
    type View<'a> = OpaqueView<'a>;
    type ViewHandle = OpaqueHandle;
}

/// connectrpc bounds a message by serde for its JSON codec, which a raw call
/// never runs.
impl serde::Serialize for Opaque {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("an opaque body has no JSON form"))
    }
}

impl<'de> serde::Deserialize<'de> for Opaque {
    fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
        Err(serde::de::Error::custom("an opaque body has no JSON form"))
    }
}

/// The `RawClient` class of the browser and Node artifacts.
#[cfg(all(feature = "raw-client", target_arch = "wasm32"))]
mod browser {
    use std::time::Duration;

    use api_bones_transport::HostFetch;
    use bytes::Bytes;
    use js_sys::{Array, Function, Object, Reflect, Uint8Array};
    use wasm_bindgen::prelude::wasm_bindgen;
    use wasm_bindgen::{JsCast as _, JsValue};

    use super::{
        BatchShape, GroupShape, ListShape, MergeShape, RawClient, RawCodec, RawGroup, RawOptions,
        RawProtocol, RawStream,
    };
    use crate::boundary::encode_call_error;
    use crate::call::{AbortFlag, CallEnv};
    use crate::error::Error;
    use crate::handle::ListCall;
    use api_bones_page::{CacheMode, Page, PageOptions, TotalKind};

    /// The rejection of an export: an encoded `bones.sdk.v1.CallError`.
    fn thrown(error: Error) -> JsValue {
        Uint8Array::from(encode_call_error(&error).as_slice()).into()
    }

    /// The member `name` of `stated`; `None` when either is absent.
    fn member(stated: &JsValue, name: &str) -> Result<Option<JsValue>, Error> {
        if stated.is_undefined() || stated.is_null() {
            return Ok(None);
        }
        Reflect::get(stated, &JsValue::from_str(name))
            .map(|held| (!held.is_undefined() && !held.is_null()).then_some(held))
            .map_err(|_| Error::invalid_argument(format!("{name} cannot be read")))
    }

    /// The paging inputs of `{pageSize, prefetch, cache}`; an absent member is
    /// its default.
    fn paging(stated: &JsValue) -> Result<PageOptions, Error> {
        let refused = |why: &str| Error::invalid_argument(why.to_owned());
        let whole = |held: JsValue| {
            held.as_f64()
                .and_then(|n| n.to_string().parse::<u32>().ok())
        };
        let mut paging = PageOptions::default();
        if let Some(held) = member(stated, "pageSize")? {
            paging.page_size =
                Some(whole(held).ok_or_else(|| refused("pageSize is not a page size"))?);
        }
        if let Some(held) = member(stated, "prefetch")? {
            paging.prefetch = match whole(held) {
                Some(0) => 0,
                Some(1) => 1,
                _ => return Err(refused("prefetch is 0 or 1")),
            };
        }
        if let Some(held) = member(stated, "cache")? {
            paging.cache = match held.as_string().as_deref() {
                Some("use") => CacheMode::Use,
                Some("bypass") => CacheMode::Bypass,
                _ => return Err(refused("cache is `use` or `bypass`")),
            };
        }
        Ok(paging)
    }

    fn set(object: &Object, name: &str, value: &JsValue) {
        // A property of a new plain object is always writable.
        let _ = Reflect::set(object, &JsValue::from_str(name), value);
    }

    /// `{items, revision, total?, fromCache, hasNext}`, each item encoded.
    fn page_of(page: &Page<Bytes>) -> JsValue {
        let items: Array = page
            .items
            .iter()
            .map(|item| Uint8Array::from(item.as_ref()))
            .collect();
        let out = Object::new();
        set(&out, "items", &items);
        set(&out, "revision", &JsValue::from_str(&page.revision));
        if let Some(total) = page.total {
            let held = Object::new();
            let kind = match total.kind {
                TotalKind::Estimate => "estimate",
                TotalKind::Exact => "exact",
            };
            set(&held, "value", &JsValue::from(total.value));
            set(&held, "kind", &JsValue::from_str(kind));
            set(&out, "total", &held);
        }
        set(&out, "fromCache", &JsValue::from_bool(page.from_cache));
        set(&out, "hasNext", &JsValue::from_bool(page.has_next));
        out.into()
    }

    /// `{parentId, call}`, or `{parentId, error}` with an encoded `CallError`.
    fn group_of(group: RawGroup) -> JsValue {
        let out = Object::new();
        set(&out, "parentId", &JsValue::from_str(&group.parent));
        match group.outcome {
            Ok(list) => set(&out, "call", &JsRawList(list).into()),
            Err(error) => set(&out, "error", &thrown(error)),
        }
        out.into()
    }

    /// Field numbers in pairs: one request's, then the other's.
    fn pairs(carried: &[u32]) -> Result<Vec<(u32, u32)>, Error> {
        let pairs = carried.chunks_exact(2);
        if !pairs.remainder().is_empty() {
            return Err(Error::invalid_argument("carried is pairs of field numbers"));
        }
        Ok(pairs.map(|pair| (pair[0], pair[1])).collect())
    }

    /// The five field numbers of a [`BatchShape`], in its order.
    fn batch_shape([elements, results, key, item, error]: [u32; 5]) -> BatchShape {
        BatchShape {
            request_elements: elements,
            response_results: results,
            result_key: (key != 0).then_some(key),
            result_item: item,
            result_error: error,
        }
    }

    /// The call inputs of `{codec, protocol, timeoutMs, signal, fetch}`; an
    /// absent member is its default.
    fn options(stated: &JsValue) -> Result<RawOptions, Error> {
        let member = |name: &str| member(stated, name);
        let refused = |why: &str| Error::invalid_argument(why.to_owned());
        let codec = match member("codec")?.map(|held| held.as_string()) {
            None => RawCodec::Proto,
            Some(Some(name)) if name == "proto" => RawCodec::Proto,
            Some(Some(name)) if name == "json" => RawCodec::Json,
            Some(_) => return Err(refused("codec is `proto` or `json`")),
        };
        let protocol = match member("protocol")?.map(|held| held.as_string()) {
            None => RawProtocol::Connect,
            Some(Some(name)) if name == "connect" => RawProtocol::Connect,
            Some(Some(name)) if name == "grpc-web" => RawProtocol::GrpcWeb,
            Some(_) => return Err(refused("protocol is `connect` or `grpc-web`")),
        };
        let timeout = member("timeoutMs")?
            .map(|held| {
                held.as_f64()
                    .and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok())
                    .ok_or_else(|| refused("timeoutMs is not a duration"))
            })
            .transpose()?;
        let abort = member("signal")?
            .map(|held| {
                held.dyn_into::<web_sys::AbortSignal>()
                    .map(|signal| AbortFlag::from_signal(Some(&signal)))
                    .map_err(|_| refused("signal is not an AbortSignal"))
            })
            .transpose()?;
        let fetch = member("fetch")?
            .map(|held| {
                held.dyn_into::<Function>()
                    .map(HostFetch::new)
                    .map_err(|_| refused("fetch is not a function"))
            })
            .transpose()?;
        Ok(RawOptions {
            codec,
            protocol,
            timeout,
            abort,
            fetch,
        })
    }

    /// A unary answer: the body and an encoded `CallMetadata`.
    #[wasm_bindgen(js_name = RawResponse, getter_with_clone)]
    pub struct JsRawResponse {
        pub body: Uint8Array,
        pub metadata: Uint8Array,
    }

    #[wasm_bindgen(js_name = RawStream)]
    pub struct JsRawStream(RawStream);

    #[wasm_bindgen(js_class = RawStream)]
    impl JsRawStream {
        pub async fn next(&self) -> Result<Option<Uint8Array>, JsValue> {
            let next = self.0.next().await.map_err(thrown)?;
            Ok(next.map(|body| Uint8Array::from(body.as_ref())))
        }

        pub fn cancel(&self) {
            self.0.cancel();
        }

        pub fn span(&self) -> Option<String> {
            self.0.span()
        }

        pub fn head(&self) -> Vec<u8> {
            self.0.head()
        }

        pub fn trailers(&self) -> Vec<u8> {
            self.0.trailers()
        }
    }

    /// The pages of a raw list.
    #[wasm_bindgen(js_name = RawList)]
    pub struct JsRawList(ListCall<Bytes>);

    #[wasm_bindgen(js_class = RawList)]
    impl JsRawList {
        /// The next page, `{items, revision, total?, fromCache, hasNext}`;
        /// `undefined` after the last page.
        pub async fn next(&self) -> Result<JsValue, JsValue> {
            let next = self.0.next().await.map_err(thrown)?;
            Ok(next.map_or(JsValue::UNDEFINED, |page| page_of(&page)))
        }

        /// The first page alone, with nothing fetched ahead.
        #[wasm_bindgen(js_name = firstPage)]
        pub async fn first_page(&self) -> Result<JsValue, JsValue> {
            let page = self.0.first_page().await.map_err(thrown)?;
            Ok(page_of(&page))
        }

        /// This list starting at `cursor`; before the first read only.
        #[wasm_bindgen(js_name = resumeAt)]
        pub fn resume_at(self, cursor: String) -> JsRawList {
            Self(self.0.resume_at(cursor))
        }

        pub fn cancel(&self) {
            self.0.cancel();
        }
    }

    #[wasm_bindgen(js_name = RawClient)]
    pub struct JsRawClient(RawClient);

    #[wasm_bindgen(js_class = RawClient)]
    impl JsRawClient {
        #[wasm_bindgen(constructor)]
        pub fn new(host: JsValue, base_url: &str) -> Result<JsRawClient, JsValue> {
            RawClient::new(&CallEnv::from_host(host), base_url)
                .map(Self)
                .map_err(thrown)
        }

        pub async fn unary(
            &self,
            envelope: Vec<u8>,
            body: Vec<u8>,
            call: JsValue,
        ) -> Result<JsRawResponse, JsValue> {
            let options = options(&call).map_err(thrown)?;
            let answer = self
                .0
                .unary(&envelope, Bytes::from(body), options)
                .await
                .map_err(thrown)?;
            Ok(JsRawResponse {
                body: Uint8Array::from(answer.body.as_ref()),
                metadata: Uint8Array::from(answer.metadata().as_slice()),
            })
        }

        pub async fn stream(
            &self,
            envelope: Vec<u8>,
            body: Vec<u8>,
            call: JsValue,
        ) -> Result<JsRawStream, JsValue> {
            let options = options(&call).map_err(thrown)?;
            self.0
                .stream(&envelope, Bytes::from(body), options)
                .await
                .map(JsRawStream)
                .map_err(thrown)
        }

        /// The field numbers are those of [`ListShape`]; `call` also takes
        /// `{pageSize, prefetch, cache}`.
        pub fn list(
            &self,
            envelope: Vec<u8>,
            body: Vec<u8>,
            request_page: u32,
            response_items: u32,
            response_page: u32,
            call: JsValue,
        ) -> Result<JsRawList, JsValue> {
            let paging = paging(&call).map_err(thrown)?;
            let options = options(&call).map_err(thrown)?;
            let shape = ListShape {
                request_page,
                response_items,
                response_page,
            };
            self.0
                .list(&envelope, Bytes::from(body), shape, options, paging)
                .map(JsRawList)
                .map_err(thrown)
        }

        /// `shape` is the field numbers of [`BatchShape`] in its order, a
        /// `result_key` of 0 marking the elements as items. Answers an encoded
        /// `BatchChunk`.
        pub async fn batch(
            &self,
            envelope: Vec<u8>,
            body: Vec<u8>,
            shape: Vec<u32>,
            call: JsValue,
        ) -> Result<Uint8Array, JsValue> {
            let options = options(&call).map_err(thrown)?;
            let shape = <[u32; 5]>::try_from(shape)
                .map(batch_shape)
                .map_err(|_| thrown(Error::invalid_argument("shape is 5 field numbers")))?;
            let chunk = self
                .0
                .batch(&envelope, Bytes::from(body), shape, options)
                .await
                .map_err(thrown)?;
            Ok(Uint8Array::from(chunk.as_slice()))
        }

        /// `shape` is the field numbers of [`BatchShape`] in its order, then
        /// the single request's id; `carried` is [`MergeShape::carried`] flat.
        /// Answers the single response's encoded message.
        pub async fn merged(
            &self,
            single: Vec<u8>,
            batch: Vec<u8>,
            body: Vec<u8>,
            shape: Vec<u32>,
            carried: Vec<u32>,
            call: JsValue,
        ) -> Result<Uint8Array, JsValue> {
            let options = options(&call).map_err(thrown)?;
            let [elements, results, key, item, error, request_id] = shape[..] else {
                return Err(thrown(Error::invalid_argument("shape is 6 field numbers")));
            };
            let shape = MergeShape {
                request_id,
                batch: batch_shape([elements, results, key, item, error]),
                carried: pairs(&carried).map_err(thrown)?,
            };
            let answer = self
                .0
                .merged(&single, &batch, Bytes::from(body), shape, options)
                .await
                .map_err(thrown)?;
            Ok(Uint8Array::from(answer.as_ref()))
        }

        /// `shape` is the field numbers of [`GroupShape`] in its order, those
        /// of its list included; `carried` is [`GroupShape::carried`] flat.
        /// Answers one `{parentId, call}` or `{parentId, error}` per parent;
        /// `call` also takes `{pageSize, prefetch, cache}`.
        pub async fn grouped(
            &self,
            batch: Vec<u8>,
            single: Vec<u8>,
            body: Vec<u8>,
            shape: Vec<u32>,
            carried: Vec<u32>,
            call: JsValue,
        ) -> Result<Array, JsValue> {
            let paging = paging(&call).map_err(thrown)?;
            let options = options(&call).map_err(thrown)?;
            let [
                request_elements,
                response_groups,
                group_key,
                group_items,
                group_page,
                group_error,
                list_parent,
                request_page,
                response_items,
                response_page,
            ] = shape[..]
            else {
                return Err(thrown(Error::invalid_argument("shape is 10 field numbers")));
            };
            let shape = GroupShape {
                request_elements,
                response_groups,
                group_key,
                group_items,
                group_page,
                group_error,
                list_parent,
                list: ListShape {
                    request_page,
                    response_items,
                    response_page,
                },
                carried: pairs(&carried).map_err(thrown)?,
            };
            let groups = self
                .0
                .grouped(&batch, &single, Bytes::from(body), shape, options, paging)
                .await
                .map_err(thrown)?;
            Ok(groups.into_iter().map(group_of).collect())
        }
    }
}

// SPDX-License-Identifier: MIT
//! What one send of a call carries: the credential, the trace context, the
//! call's one deadline, the env's cookie jar and its client identity. And what
//! is recorded of that send on the wire.

#[cfg(exchange)]
use std::any::TypeId;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use api_bones::connect::SendsThrough;
use api_bones_batch::{BONES_LIST_CACHE, CREDENTIAL_HEADERS, Credential, HeaderPair};
use api_bones_page::ListMetadata;
#[cfg(target_arch = "wasm32")]
use api_bones_transport::HostFetch;
#[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
use api_bones_transport::ServerTrust;
#[cfg(not(target_arch = "wasm32"))]
use api_bones_transport::identity::unidentified_refusal;
use api_bones_transport::{Background, Deadline};
#[cfg(exchange)]
use api_bones_transport::{
    ClientPresentation, CookieJar, HttpTransport, PeerPin, stream_was_reset,
};
use api_bones_transport::{WireErrorCode, WireFacts, WireRecorder, wire_facts};
use bytes::Bytes;
use connectrpc::ConnectError;
use connectrpc::ErrorCode;
use connectrpc::client::{BoxFuture, CallOptions, ClientBody, ClientTransport};
use http::header::{ACCEPT_LANGUAGE, HeaderName, HeaderValue, IF_NONE_MATCH};
use http::{Request, Response};
use http_body::{Body, Frame, SizeHint};

#[cfg(exchange)]
use super::peers;
use super::refusal;
use crate::baggage;
use crate::error::with_sdk_wire;
use crate::error::{CALL_BUDGET_ELAPSED, CANCELED, Error, sdk_refusal};

/// The headers only the call itself writes; a credential naming one is refused.
const CALL_HEADERS: [&str; 4] = ["traceparent", "tracestate", "baggage", "accept-language"];

/// A failed frame of a response body: the facts it carried, what it says, and
/// whether neither this client nor a GOAWAY reset its stream.
type BodyFailure = (Option<WireFacts>, String, bool);

/// What the native transport says of a stream the peer reset with `code`, for
/// the codes only a peer puts on a stream this client did not close.
fn received_reset(code: WireErrorCode) -> Option<String> {
    use WireErrorCode as Code;
    let from_peer = matches!(
        code,
        Code::H2InternalError
            | Code::H2EnhanceYourCalm
            | Code::H2InadequateSecurity
            | Code::H2Http11Required
            | Code::H2ConnectError
    );
    let reason = code.h2_reason().filter(|_| from_peer)?;
    Some(format!("stream error received: {reason}"))
}

/// What the transport and the response body record of one send.
#[derive(Clone, Default, Debug)]
pub(crate) struct AttemptWire {
    /// Filled by the transport when the send, or its response body, is dropped.
    recorder: WireRecorder,
    /// The latest failed frame of the response body.
    body: Arc<Mutex<Option<BodyFailure>>>,
    /// The status and hop facts of a 5xx response.
    hop: Arc<Mutex<Option<(u16, WireFacts)>>>,
}

impl AttemptWire {
    /// `error` with the facts of this send's failed response body, when the
    /// client built `error` from that failure. The client states such a failure
    /// as text only, so it is known by its code, by carrying no server detail
    /// and by ending in the failure's own words. An error that carries facts of
    /// its own is left as it is. A stream the Node lane knows the peer reset
    /// ends in the native transport's words for it.
    pub(crate) fn attach(&self, error: ConnectError) -> ConnectError {
        if let Some(facts) = self.hop_facts(&error) {
            return with_sdk_wire(error, facts);
        }
        if wire_facts(&error).is_some()
            || !matches!(
                error.code,
                ErrorCode::Internal | ErrorCode::DeadlineExceeded
            )
            || !error.details.is_empty()
        {
            return error;
        }
        let failed = self
            .body
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((Some(facts), shown, reset)) = failed else {
            return error;
        };
        let Some(context) = error
            .message
            .as_deref()
            .and_then(|message| message.strip_suffix(shown.as_str()))
            .filter(|context| context.ends_with(": "))
        else {
            return error;
        };
        let mut error = error.clone();
        if let Some(reset) = reset.then(|| received_reset(facts.error_code)).flatten() {
            error.message = Some(format!("{context}{reset}"));
        }
        with_sdk_wire(error, facts)
    }

    /// The facts of the hop that answered this send, when `error` is what the
    /// client makes of a 5xx that is not a Connect error: no detail, and a
    /// message that opens with the HTTP status.
    fn hop_facts(&self, error: &ConnectError) -> Option<WireFacts> {
        let hop = self.hop.lock().unwrap_or_else(PoisonError::into_inner);
        let (status, facts) = hop.as_ref()?;
        let named = format!("HTTP error {status}");
        let non_connect = error.details.is_empty()
            && error
                .message
                .as_deref()
                .is_some_and(|message| message.starts_with(&named));
        non_connect.then(|| facts.clone())
    }

    /// Whether the response began and its body then failed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn body_failed(&self) -> bool {
        self.body
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The send answered with an error of its own, so it was not abandoned:
    /// what the transport recorded as it let go of the response is dropped.
    pub(crate) fn failed(&self) {
        let _ = self.recorder.take();
    }

    /// `refusal`, the core's own for a send it abandoned, with the facts the
    /// transport recorded when the send was dropped. Call it after the drop.
    pub(crate) fn abandoned(&self, refusal: ConnectError) -> ConnectError {
        match self.recorder.take() {
            Some(facts) => with_sdk_wire(refusal, facts),
            None => refusal,
        }
    }
}

impl AttemptWire {
    /// `error`, the one a call ends with, with the facts of this send: those of
    /// the abandoned send for the core's own `canceled` and budget refusals,
    /// those of a failed response body otherwise.
    pub(crate) fn delivered(&self, error: ConnectError) -> ConnectError {
        if refusal::is(&error, CANCELED) || refusal::is(&error, CALL_BUDGET_ELAPSED) {
            self.abandoned(error)
        } else {
            self.attach(error)
        }
    }
}

/// The record of the latest send of a call: the one a delivered failure came
/// from. The record of a send that was replayed is let go.
#[derive(Default, Debug)]
pub(crate) struct LatestAttempt(Mutex<AttemptWire>);

impl LatestAttempt {
    /// `attempt` is now the latest send.
    pub(crate) fn sending(&self, attempt: &Attempt) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = attempt.carried.wire.clone();
    }

    /// `canceled`, with the facts of the latest send when it was abandoned.
    /// Call it after the send was dropped.
    pub(crate) fn canceled(&self) -> Error {
        Error::from(self.wire().abandoned(refusal::canceled()))
    }

    /// The record of the latest send; empty before the first.
    pub(crate) fn wire(&self) -> AttemptWire {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// What a send carries beside its headers, the same in the [`Attempt`] and in
/// the transport it wraps.
#[derive(Clone)]
struct Carried {
    deadline: Option<Deadline>,
    #[cfg(exchange)]
    jar: Option<CookieJar>,
    #[cfg(exchange)]
    presentation: Option<ClientPresentation>,
    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
    server_trust: Option<Arc<ServerTrust>>,
    #[cfg(exchange)]
    pin: Option<PeerPin>,
    background: bool,
    #[cfg(target_arch = "wasm32")]
    host_fetch: Option<HostFetch>,
    wire: AttemptWire,
}

/// One send of a call, handed to the caller's fetch closure.
///
/// The headers are the credential read just before this send, `traceparent`
/// and, when the call has them, `tracestate`, `baggage` and `accept-language`. The deadline is the one instant
/// the whole call shares: every retry sees the same [`Deadline`]. A stream's
/// open carries none: the server is not told a budget it would apply to the
/// whole stream. The cookie jar, the client identity, the server trust and the
/// credential's peer pin, when the env has them, travel with every send; the pin carries
/// the `authorization` the credential wrote. A clone is the same send and
/// shares its wire record.
#[derive(Clone)]
pub struct Attempt {
    headers: Vec<HeaderPair>,
    carried: Carried,
}

/// Names the headers and shows no credential: the values of the credential
/// headers are redacted, and `baggage` shows its keys only.
impl fmt::Debug for Attempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<String> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if CREDENTIAL_HEADERS
                    .iter()
                    .any(|secret| name.eq_ignore_ascii_case(secret))
                {
                    format!("{name}: <redacted>")
                } else if name.eq_ignore_ascii_case("baggage") {
                    let value = String::from_utf8_lossy(value);
                    let keys: Vec<&str> = baggage::keys_of(&value).collect();
                    format!("{name}: {keys:?}")
                } else {
                    format!("{name}: {}", String::from_utf8_lossy(value))
                }
            })
            .collect();
        let mut shown = f.debug_struct("Attempt");
        shown
            .field("headers", &headers)
            .field("deadline", &self.carried.deadline);
        #[cfg(exchange)]
        shown
            .field("jar", &self.carried.jar)
            .field("presentation", &self.carried.presentation)
            .field("pin", &self.carried.pin);
        shown
            .field("background", &self.carried.background)
            .field("wire", &self.carried.wire)
            .finish()
    }
}

impl Attempt {
    /// A send carrying `credential`'s headers followed by `trace`.
    ///
    /// # Errors
    /// `failed_precondition` when the credential names a header the call
    /// writes, in any case.
    pub(crate) fn new(
        credential: Credential,
        trace: &[HeaderPair],
        deadline: Option<Deadline>,
        #[cfg(exchange)] jar: Option<CookieJar>,
        #[cfg(exchange)] presentation: Option<ClientPresentation>,
    ) -> Result<Self, ConnectError> {
        let mut headers = credential.headers;
        if headers.iter().any(|(name, _)| {
            CALL_HEADERS
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
        }) {
            return Err(sdk_refusal(
                "the credential carries a header the call writes",
            ));
        }
        headers.extend_from_slice(trace);
        Ok(Self {
            headers,
            carried: Carried {
                deadline,
                #[cfg(exchange)]
                jar,
                #[cfg(exchange)]
                presentation,
                #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
                server_trust: None,
                #[cfg(exchange)]
                pin: None,
                background: false,
                #[cfg(target_arch = "wasm32")]
                host_fetch: None,
                wire: AttemptWire::default(),
            },
        })
    }

    /// This send asking for its answer in `language`, when there is one.
    pub(crate) fn speaking(mut self, language: Option<&str>) -> Self {
        if let Some(tag) = language {
            self.headers
                .push((ACCEPT_LANGUAGE.as_str().to_owned(), tag.as_bytes().to_vec()));
        }
        self
    }

    /// This send held to the server trust of its env, when there is one.
    #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
    pub(crate) fn under(mut self, server_trust: Option<Arc<ServerTrust>>) -> Self {
        self.carried.server_trust = server_trust;
        self
    }

    /// This send pinned to the peers its credential declares.
    #[cfg(exchange)]
    pub(crate) fn pinned(mut self, pin: Option<PeerPin>) -> Self {
        self.carried.pin = pin;
        self
    }

    /// This send marked as one nobody waits for, when `background`.
    pub(crate) fn background(mut self, background: bool) -> Self {
        self.carried.background = background;
        self
    }

    /// This send made with the caller's own `fetch`, when it has one.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn fetching(mut self, fetch: Option<HostFetch>) -> Self {
        self.carried.host_fetch = fetch;
        self
    }

    /// This send with a list's cache metadata: `bones-list-cache: 1` when the
    /// list opts in, and `if-none-match` when it holds a revision to confirm.
    #[must_use]
    pub fn with_list(mut self, list: &ListMetadata) -> Self {
        if list.cache_opt_in {
            self.headers
                .push((BONES_LIST_CACHE.as_str().to_owned(), b"1".to_vec()));
        }
        if let Some(revision) = &list.if_none_match {
            self.headers.push((
                IF_NONE_MATCH.as_str().to_owned(),
                revision.as_bytes().to_vec(),
            ));
        }
        self
    }

    /// This send with the header `name`, lower-case.
    pub(super) fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .push((name.to_owned(), value.as_bytes().to_vec()));
        self
    }

    /// The headers this send carries, names lower-case.
    #[must_use]
    pub fn headers(&self) -> &[HeaderPair] {
        &self.headers
    }

    /// When the call's budget runs out; `None` for a stream's open, which
    /// states no budget to the server.
    #[must_use]
    pub fn deadline(&self) -> Option<Deadline> {
        self.carried.deadline
    }

    /// The headers of this send as the generated client's call options.
    ///
    /// # Errors
    /// `invalid_argument` when a header does not fit HTTP.
    pub fn options(&self) -> Result<CallOptions, ConnectError> {
        let mut pairs = Vec::with_capacity(self.headers.len());
        for (name, value) in &self.headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| ConnectError::invalid_argument("invalid header name"))?;
            let value = HeaderValue::from_bytes(value)
                .map_err(|_| ConnectError::invalid_argument("invalid header value"))?;
            pairs.push((name, value));
        }
        Ok(CallOptions::default().with_headers(pairs))
    }

    /// `inner`, with this send's deadline, cookie jar and client identity,
    /// when it has them, on every request it sends, and with what happens on
    /// the wire recorded for the send.
    #[must_use]
    pub fn transport<T: ClientTransport + SendsThrough>(&self, inner: T) -> WithCall<T> {
        WithCall {
            inner,
            carried: self.carried.clone(),
        }
    }
}

/// A transport that puts what one call carries in the extensions of every
/// request: its [`Deadline`], so the transport states the time left in the
/// timeout header and gives up when it passes, its [`CookieJar`], so the
/// transport calls as the session the jar holds, and its
/// [`ClientPresentation`], so the transport presents that certificate, and its
/// [`PeerPin`], so the transport admits only a server of that set. A send
/// under Node holding a server trust carries it, so the transport admits only
/// the server it states; over any transport but [`HttpTransport`] it is
/// refused and never reaches it. A pinned
/// send over any transport but [`HttpTransport`] is refused
/// `PEER_SET_UNANCHORED` and never reaches it: no other honors the pin. On a
/// native target a send to a workload of the fleet that is made through any
/// transport but [`HttpTransport`] ([`SendsThrough`]) is refused
/// `WORKLOAD_IDENTITY_UNAVAILABLE`, `INSECURE_IN_FLEET` over a scheme other
/// than `https`, and never reaches it, whether or not the env presents a client
/// identity. Every request also carries the send's [`WireRecorder`], and a
/// failed frame of the response body is recorded for the send. A background
/// call's request is marked [`Background`].
#[derive(Clone)]
pub struct WithCall<T> {
    inner: T,
    carried: Carried,
}

impl<T: ClientTransport + SendsThrough> ClientTransport for WithCall<T>
where
    <T::ResponseBody as Body>::Error: std::error::Error + 'static,
{
    type ResponseBody = RecordedBody<T::ResponseBody>;
    type Error = ConnectError;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(refusal) = foreign_to_the_fleet(&self.inner, request.uri()) {
            return Box::pin(std::future::ready(Err(refusal)));
        }
        #[cfg(exchange)]
        if let Some(pin) = &self.carried.pin {
            if TypeId::of::<T>() != TypeId::of::<HttpTransport>() {
                return Box::pin(std::future::ready(Err(peers::unanchored(
                    "the credential names its peers and the transport cannot verify them",
                ))));
            }
            request.extensions_mut().insert(pin.clone());
        }
        #[cfg(all(exchange, feature = "wasm", target_arch = "wasm32"))]
        if let Some(server_trust) = &self.carried.server_trust {
            if TypeId::of::<T>() != TypeId::of::<HttpTransport>() {
                return Box::pin(std::future::ready(Err(sdk_refusal(
                    "the env states a server trust and the transport cannot hold to it",
                ))));
            }
            request
                .extensions_mut()
                .insert(ServerTrust::clone(server_trust));
        }
        if let Some(deadline) = self.carried.deadline {
            request.extensions_mut().insert(deadline);
        }
        #[cfg(exchange)]
        if let Some(jar) = &self.carried.jar {
            request.extensions_mut().insert(jar.clone());
        }
        #[cfg(exchange)]
        if let Some(presentation) = &self.carried.presentation {
            request.extensions_mut().insert(presentation.clone());
        }
        if self.carried.background {
            request.extensions_mut().insert(Background);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(fetch) = &self.carried.host_fetch {
            request.extensions_mut().insert(fetch.clone());
        }
        request
            .extensions_mut()
            .insert(self.carried.wire.recorder.clone());
        #[cfg(exchange)]
        let failure = Arc::clone(&self.carried.wire.body);
        let hop = Arc::clone(&self.carried.wire.hop);
        let sent = self.inner.send(request);
        Box::pin(async move {
            sent.await.map_err(send_failure).map(|response| {
                if response.status().is_server_error() {
                    *hop.lock().unwrap_or_else(PoisonError::into_inner) = Some((
                        response.status().as_u16(),
                        WireFacts::of_hop_answer(response.headers()),
                    ));
                }
                response.map(|inner| RecordedBody {
                    inner: Box::pin(inner),
                    #[cfg(exchange)]
                    failure,
                })
            })
        })
    }
}

/// The refusal of a send to `uri` when it names a workload of the fleet and any
/// transport it is made through is not the platform's own.
#[cfg(not(target_arch = "wasm32"))]
fn foreign_to_the_fleet(inner: &impl SendsThrough, uri: &http::Uri) -> Option<ConnectError> {
    let refusal = unidentified_refusal(uri.scheme_str().unwrap_or_default(), uri.host()?)?;
    let mut foreign = false;
    inner.sends_through(&mut |through| foreign |= !through.is::<HttpTransport>());
    foreign.then_some(refusal)
}

/// A transport's send failure as the generated client reads one: the
/// [`ConnectError`] in its source chain, else `unavailable` keeping the
/// failure as its source.
fn send_failure<E: std::error::Error + Send + Sync + 'static>(error: E) -> ConnectError {
    let first: &(dyn std::error::Error + 'static) = &error;
    let carried = std::iter::successors(Some(first), |link| link.source())
        .find_map(|link| link.downcast_ref::<ConnectError>().cloned());
    carried.unwrap_or_else(|| ConnectError::unavailable_from_transport("request failed", error))
}

/// The response body of a [`WithCall`] send: the transport's own, handed
/// through unchanged, with a failed frame recorded for the send.
#[derive(Debug)]
pub struct RecordedBody<B> {
    inner: Pin<Box<B>>,
    #[cfg(exchange)]
    failure: Arc<Mutex<Option<BodyFailure>>>,
}

impl<B> Body for RecordedBody<B>
where
    B: Body<Data = Bytes>,
    B::Error: std::error::Error + 'static,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, B::Error>>> {
        let polled = self.inner.as_mut().poll_frame(cx);
        #[cfg(exchange)]
        if let Poll::Ready(Some(Err(error))) = &polled {
            *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some((
                wire_facts(error).cloned(),
                error.to_string(),
                stream_was_reset(error),
            ));
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::Error;
    use crate::call::refusal;
    use api_bones_batch::Identity;
    use api_bones_rt::Instant;
    use api_bones_transport::{HttpTransport, WireStage};
    use http_body_util::{BodyExt as _, Empty, Full};
    use std::net::{SocketAddr, TcpListener};
    use std::time::Duration;

    fn attempt(headers: &[(&str, &[u8])]) -> Attempt {
        attempt_with(headers, true)
    }

    fn attempt_with(headers: &[(&str, &[u8])], deadline: bool) -> Attempt {
        let trace = [("traceparent", b"00-a-b-01".as_slice())];
        built(headers, &trace, deadline).expect("a sendable credential")
    }

    fn built(
        headers: &[(&str, &[u8])],
        trace: &[(&str, &[u8])],
        deadline: bool,
    ) -> Result<Attempt, ConnectError> {
        let pairs = |headers: &[(&str, &[u8])]| -> Vec<HeaderPair> {
            headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.to_vec()))
                .collect()
        };
        let credential = Credential {
            identity: Identity::default(),
            headers: pairs(headers),
        };
        Attempt::new(
            credential,
            &pairs(trace),
            deadline.then(|| Deadline(Instant::now() + Duration::from_secs(1))),
            None,
            None,
        )
    }

    #[test]
    fn the_credential_comes_first_and_the_trace_context_follows() {
        let sent = attempt(&[("authorization", b"Bearer t")]);
        let names: Vec<_> = sent
            .headers()
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, ["authorization", "traceparent"]);
    }

    #[test]
    fn list_metadata_adds_the_cache_headers_it_names() {
        let both = attempt(&[]).with_list(&ListMetadata {
            cache_opt_in: true,
            if_none_match: Some("\"r1\"".to_owned()),
        });
        let sent: Vec<_> = both
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_slice()))
            .collect();
        assert!(sent.contains(&("bones-list-cache", b"1".as_slice())));
        assert!(sent.contains(&("if-none-match", b"\"r1\"".as_slice())));
        let none = attempt(&[]).with_list(&ListMetadata::default());
        assert_eq!(none.headers().len(), 1, "only the trace context");
        let opted_in = attempt(&[]).with_list(&ListMetadata {
            cache_opt_in: true,
            if_none_match: None,
        });
        assert!(
            !opted_in
                .headers()
                .iter()
                .any(|(name, _)| name == "if-none-match")
        );
    }

    #[test]
    fn debug_names_every_header_and_shows_no_credential() {
        let sent = attempt(&[
            ("authorization", b"Bearer s3cret-token"),
            ("Brefwiz-Relayed-Credential", b"relayed-s3cret"),
            ("x-request", b"visible"),
        ]);
        let shown = format!("{sent:?}");
        assert!(!shown.contains("s3cret"), "{shown}");
        for name in [
            "authorization",
            "Brefwiz-Relayed-Credential",
            "traceparent",
            "x-request",
        ] {
            assert!(shown.contains(name), "{name} in {shown}");
        }
        assert!(shown.contains("visible"));
    }

    #[test]
    fn new_refuses_a_credential_that_names_a_trace_header() {
        for name in [
            "traceparent",
            "tracestate",
            "baggage",
            "Baggage",
            "TraceParent",
        ] {
            let headers = [("x-request", b"a".as_slice()), (name, b"b".as_slice())];
            let refused = built(&headers, &[], true).expect_err(name);
            assert_eq!(refused.code, ErrorCode::FailedPrecondition, "{name}");
            assert!(crate::error::is_sdk_refusal(&refused), "{name}");
            assert_eq!(
                refused.message.as_deref(),
                Some("the credential carries a header the call writes")
            );
        }
    }

    #[test]
    fn debug_shows_the_baggage_keys_only() {
        let trace = [("baggage", b"user=alice;p=hidden,tier=gold".as_slice())];
        let sent = built(&[], &trace, true).expect("sendable");
        let shown = format!("{sent:?}");
        assert!(
            shown.contains(r#"baggage: [\"user\", \"tier\"]"#),
            "{shown}"
        );
        for hidden in ["alice", "hidden", "gold"] {
            assert!(!shown.contains(hidden), "{hidden} in {shown}");
        }
    }

    #[test]
    fn the_headers_become_call_options() {
        assert!(attempt(&[("authorization", b"Bearer t")]).options().is_ok());
    }

    #[test]
    fn a_header_that_does_not_fit_http_is_an_invalid_argument() {
        for bad in [attempt(&[("bad name", b"x")]), attempt(&[("x", b"a\nb")])] {
            let refusal = bad.options().expect_err("not HTTP");
            assert_eq!(refusal.code, connectrpc::ErrorCode::InvalidArgument);
        }
    }

    #[derive(Clone, Default)]
    struct Recorder {
        seen: Arc<Mutex<Vec<Option<Deadline>>>>,
        jars: Arc<Mutex<Vec<bool>>>,
    }

    impl SendsThrough for Recorder {
        fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
            visit(self);
        }
    }

    impl ClientTransport for Recorder {
        type ResponseBody = Empty<Bytes>;
        type Error = ConnectError;

        fn send(
            &self,
            request: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
            self.seen
                .lock()
                .expect("recorder")
                .push(request.extensions().get::<Deadline>().copied());
            self.jars
                .lock()
                .expect("recorder")
                .push(request.extensions().get::<CookieJar>().is_some());
            Box::pin(async { Err(ConnectError::unavailable("recorded")) })
        }
    }

    fn pinned_attempt() -> Attempt {
        let peers = std::collections::BTreeSet::from(["spiffe://prod/svc/a".to_owned()]);
        let pin = PeerPin::new(Arc::new(peers)).expect("usable");
        attempt(&[]).pinned(Some(pin))
    }

    fn empty_request() -> Request<ClientBody> {
        Request::new(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed(),
        )
    }

    #[tokio::test]
    async fn a_pinned_send_never_reaches_a_transport_that_cannot_verify_the_pin() {
        let recorder = Recorder::default();
        let transport = pinned_attempt().transport(recorder.clone());
        let refused = transport
            .send(empty_request())
            .await
            .map(drop)
            .expect_err("refused");
        assert_eq!(Error::from(refused).code, "PEER_SET_UNANCHORED");
        assert!(recorder.seen.lock().expect("recorder").is_empty());
    }

    #[tokio::test]
    async fn the_http_transport_refuses_a_pinned_send_without_a_client_identity() {
        let transport = pinned_attempt().transport(HttpTransport::h2c());
        let refused = transport
            .send(empty_request())
            .await
            .map(drop)
            .expect_err("refused");
        assert_eq!(Error::from(refused).code, "PEER_SET_UNANCHORED");
    }

    #[tokio::test]
    async fn only_the_platform_transport_reaches_a_workload_of_the_fleet() {
        const FLEET: &str = "https://billing.prod.svc.cluster.local:8443/pkg.Service/Method";
        const PUBLIC: &str = "https://api.example.com/pkg.Service/Method";
        let to = |url: &str| Request::post(url).body(empty()).expect("request");
        let mut presenting = attempt(&[]);
        presenting.carried.presentation = Some(crate::call::peers::tests::presentation(&[]));
        for sent in [attempt(&[]), presenting] {
            let recorder = Recorder::default();
            let refused = sent
                .transport(recorder.clone())
                .send(to(FLEET))
                .await
                .map(drop)
                .expect_err("refused");
            assert!(api_bones::connect::is_local_peer_refusal(&refused));
            assert_eq!(Error::from(refused).code, "WORKLOAD_IDENTITY_UNAVAILABLE");
            assert!(recorder.seen.lock().expect("recorder").is_empty());
            sent.transport(recorder.clone())
                .send(to(PUBLIC))
                .await
                .expect_err("recorded failure");
            assert_eq!(recorder.seen.lock().expect("recorder").len(), 1);
        }
    }

    #[test]
    fn a_public_read_lane_doing_its_own_io_is_refused_the_fleet() {
        let fleet = http::Uri::from_static("https://billing.prod.svc/pkg.Service/Method");
        let platform = api_bones::connect::PublicReadTransport::new(
            HttpTransport::h2c(),
            HttpTransport::h2c(),
            std::collections::HashMap::default(),
        );
        assert!(foreign_to_the_fleet(&platform, &fleet).is_none());
        let foreign_lane = api_bones::connect::PublicReadTransport::new(
            HttpTransport::h2c(),
            Recorder::default(),
            std::collections::HashMap::default(),
        );
        assert!(foreign_to_the_fleet(&foreign_lane, &fleet).is_some());
    }

    #[derive(Debug)]
    struct Wrapped(ConnectError);

    impl fmt::Display for Wrapped {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("wrapped")
        }
    }

    impl std::error::Error for Wrapped {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn a_send_failure_is_the_connect_error_in_its_chain_or_unavailable() {
        let kept = send_failure(Wrapped(ConnectError::failed_precondition("inner")));
        assert_eq!(kept.code, ErrorCode::FailedPrecondition);
        assert_eq!(kept.message.as_deref(), Some("inner"));
        let other = send_failure(std::io::Error::other("boom"));
        assert_eq!(other.code, ErrorCode::Unavailable);
        assert_eq!(other.message.as_deref(), Some("request failed: boom"));
        assert!(std::error::Error::source(&other).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn the_transport_stamps_the_calls_deadline_on_the_request() {
        let sent = attempt(&[]);
        let recorder = Recorder::default();
        let transport = sent.transport(recorder.clone());
        let body: ClientBody = Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed();
        let request = Request::new(body);
        transport.send(request).await.expect_err("recorded failure");
        assert_eq!(
            *recorder.seen.lock().expect("recorder"),
            vec![sent.deadline()]
        );
        assert!(sent.deadline().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn an_attempt_without_a_deadline_stamps_none_on_the_request() {
        let sent = attempt_with(&[], false);
        assert_eq!(sent.deadline(), None);
        let recorder = Recorder::default();
        let transport = sent.transport(recorder.clone());
        let body: ClientBody = Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed();
        transport
            .send(Request::new(body))
            .await
            .expect_err("recorded failure");
        assert_eq!(*recorder.seen.lock().expect("recorder"), vec![None]);
    }

    #[tokio::test]
    async fn the_transport_puts_the_envs_cookie_jar_on_the_request() {
        let mut sent = attempt_with(&[], false);
        sent.carried.jar = Some(CookieJar::new("https://app.example.com").expect("origin"));
        let recorder = Recorder::default();
        for sent in [sent, attempt_with(&[], false)] {
            let body: ClientBody = Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed();
            sent.transport(recorder.clone())
                .send(Request::new(body))
                .await
                .expect_err("recorded failure");
        }
        assert_eq!(*recorder.jars.lock().expect("recorder"), vec![true, false]);
    }

    fn empty() -> ClientBody {
        Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed()
    }

    fn post(addr: SocketAddr) -> Request<ClientBody> {
        Request::post(format!("http://{addr}/pkg.Service/Method"))
            .body(empty())
            .expect("request")
    }

    fn facts() -> WireFacts {
        WireFacts {
            remote: None,
            stage: WireStage::AfterResponseHead,
            tls_version: None,
            alpn: None,
            bytes_written: Some(1),
            bytes_read: Some(2),
            error_code: WireErrorCode::H2InternalError,
            presented: None,
            certificate: None,
            hop_headers: Vec::new(),
        }
    }

    fn after_body_failure(facts: Option<WireFacts>) -> AttemptWire {
        let wire = AttemptWire::default();
        *wire.body.lock().expect("slot") = Some((facts, "stream reset".to_owned(), false));
        wire
    }

    fn attached(wire: &AttemptWire, error: ConnectError) -> Option<WireFacts> {
        Error::from(wire.attach(error)).wire().cloned()
    }

    #[test]
    fn a_non_connect_5xx_carries_only_the_hop_headers_it_may() {
        let mut headers = http::HeaderMap::new();
        for (name, value) in [
            ("server", "envoy".to_owned()),
            ("via", "1.1 edge".to_owned()),
            ("x-envoy-upstream-service-time", "9".repeat(400)),
            ("authorization", "Bearer secret".to_owned()),
            ("cookie", "session=secret".to_owned()),
            ("set-cookie", "session=secret".to_owned()),
        ] {
            headers.append(name, value.parse().expect("header"));
        }
        let wire = AttemptWire::default();
        *wire.hop.lock().expect("slot") = Some((504, WireFacts::of_hop_answer(&headers)));
        let facts = attached(&wire, ConnectError::unavailable("HTTP error 504: upstream"))
            .expect("facts of the hop");
        let kept: Vec<(&str, usize)> = facts
            .hop_headers
            .iter()
            .map(|header| (header.name.as_str(), header.value.len()))
            .collect();
        assert_eq!(
            kept,
            [
                ("server", 5),
                ("via", 8),
                ("x-envoy-upstream-service-time", 256)
            ]
        );
        for answered in ["upstream timed out", "HTTP error 502: other"] {
            assert_eq!(attached(&wire, ConnectError::unavailable(answered)), None);
        }
    }

    #[test]
    fn the_error_the_client_built_from_a_failed_body_gets_its_facts() {
        let wire = after_body_failure(Some(facts()));
        for error in [
            ConnectError::internal("failed to read the body: stream reset"),
            ConnectError::deadline_exceeded("after the deadline elapsed: stream reset"),
        ] {
            assert_eq!(attached(&wire, error), Some(facts()));
        }
    }

    #[test]
    fn any_other_error_gets_no_facts_from_a_failed_body() {
        let wire = after_body_failure(Some(facts()));
        let mut detailed = ConnectError::internal("read: stream reset");
        detailed.details = refusal::canceled().details;
        for error in [
            ConnectError::unavailable("read: stream reset"),
            ConnectError::internal("read: something else"),
            ConnectError::internal("stream reset"),
            detailed,
        ] {
            assert_eq!(attached(&wire, error), None);
        }
        for wire in [after_body_failure(None), AttemptWire::default()] {
            let error = ConnectError::internal("read: stream reset");
            assert_eq!(attached(&wire, error), None);
        }
    }

    fn message_after(shown: &str, code: WireErrorCode, reset: bool) -> Option<String> {
        let wire = AttemptWire::default();
        let failed = WireFacts {
            error_code: code,
            ..facts()
        };
        *wire.body.lock().expect("slot") = Some((Some(failed), shown.to_owned(), reset));
        wire.attach(ConnectError::internal(format!("read: {shown}")))
            .message
    }

    const PEER_ONLY: [WireErrorCode; 5] = [
        WireErrorCode::H2InternalError,
        WireErrorCode::H2EnhanceYourCalm,
        WireErrorCode::H2InadequateSecurity,
        WireErrorCode::H2Http11Required,
        WireErrorCode::H2ConnectError,
    ];

    const NODE_RESET: &str = "unavailable: Stream closed with error code NGHTTP2_INTERNAL_ERROR";
    const NODE_CLOSED: &str = "unavailable: the stream closed before it ended (code 2)";

    #[test]
    fn a_stream_the_peer_reset_reads_as_the_native_transport_says_it() {
        use WireErrorCode as Code;
        for code in PEER_ONLY {
            let reason = code.h2_reason().expect("an h2 code");
            for shown in [NODE_RESET, NODE_CLOSED] {
                assert_eq!(
                    message_after(shown, code, true),
                    Some(format!("read: stream error received: {reason}"))
                );
            }
        }
        for code in [
            Code::H2NoError,
            Code::H2ProtocolError,
            Code::H2FlowControlError,
            Code::H2SettingsTimeout,
            Code::H2StreamClosed,
            Code::H2FrameSizeError,
            Code::H2RefusedStream,
            Code::H2Cancel,
            Code::H2CompressionError,
            Code::ConnectionReset,
        ] {
            assert_eq!(
                message_after(NODE_RESET, code, true),
                Some(format!("read: {NODE_RESET}"))
            );
        }
    }

    #[test]
    fn a_goaway_or_a_stream_this_client_closed_is_never_rewritten() {
        let goaway = "unavailable: Session closed with error code NGHTTP2_INTERNAL_ERROR";
        for code in PEER_ONLY {
            for shown in [goaway, NODE_RESET, NODE_CLOSED] {
                assert_eq!(
                    message_after(shown, code, false),
                    Some(format!("read: {shown}"))
                );
            }
        }
    }

    /// A body whose one frame fails with `E`.
    #[derive(Debug)]
    struct Failing<E>(Option<E>);

    impl<E: std::error::Error + Unpin> Body for Failing<E> {
        type Data = Bytes;
        type Error = E;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, E>>> {
            Poll::Ready(self.0.take().map(Err))
        }
    }

    /// A transport that answers every send with a body that fails with
    /// `broken`.
    #[derive(Clone)]
    struct Breaking(Arc<Mutex<Option<ConnectError>>>);

    impl SendsThrough for Breaking {
        fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
            visit(self);
        }
    }

    impl ClientTransport for Breaking {
        type ResponseBody = Failing<ConnectError>;
        type Error = ConnectError;

        fn send(
            &self,
            _: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
            let broken = self.0.lock().expect("breaking").take();
            Box::pin(async { Ok(Response::new(Failing(broken))) })
        }
    }

    /// The failure of a send to a port nothing listens on, which carries the
    /// transport's facts.
    async fn refused() -> ConnectError {
        let addr = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port");
        HttpTransport::h2c()
            .send(post(addr))
            .await
            .err()
            .expect("nothing listens")
    }

    #[tokio::test]
    async fn a_failed_frame_passes_through_and_is_recorded_for_the_send() {
        let error = refused().await;
        let (carried, shown) = (wire_facts(&error).cloned(), error.to_string());
        assert!(carried.is_some());
        let sent = attempt_with(&[], false);
        let latest = LatestAttempt::default();
        latest.sending(&sent);
        let mut body = sent
            .transport(Breaking(Arc::new(Mutex::new(Some(error)))))
            .send(Request::new(empty()))
            .await
            .expect("a response head")
            .into_body();
        let passed = body.frame().await.expect("a frame").expect_err("it fails");
        assert_eq!(passed.to_string(), shown);
        assert_eq!(
            *latest.wire().body.lock().expect("slot"),
            Some((carried, shown, false))
        );
    }

    #[tokio::test]
    async fn a_body_that_does_not_fail_records_nothing() {
        let wire = AttemptWire::default();
        let mut body = RecordedBody {
            inner: Box::pin(Full::new(Bytes::from_static(b"ok"))),
            failure: Arc::clone(&wire.body),
        };
        assert!(!body.is_end_stream());
        assert_eq!(body.size_hint().exact(), Some(2));
        assert!(body.frame().await.expect("a frame").is_ok());
        assert!(body.is_end_stream());
        assert!(wire.body.lock().expect("slot").is_none());
    }

    #[tokio::test]
    async fn a_send_dropped_after_its_dial_states_its_facts_on_the_refusal() {
        // Never accepted: the kernel completes the connect, nothing answers.
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("address");
        let sent = attempt_with(&[], false);
        let pending = sent.transport(HttpTransport::h2c()).send(post(addr));
        assert!(
            tokio::time::timeout(Duration::from_millis(500), pending)
                .await
                .is_err(),
            "nothing answers"
        );
        let error = Error::from(sent.carried.wire.abandoned(refusal::canceled()));
        assert_eq!(error.code, crate::CANCELED);
        let facts = error.wire().expect("facts");
        assert_eq!(facts.remote, Some(addr));
        assert_eq!(facts.error_code, WireErrorCode::Canceled);
    }

    #[test]
    fn a_send_that_recorded_nothing_leaves_the_refusal_without_facts() {
        let wire = LatestAttempt::default().wire();
        let error = Error::from(wire.abandoned(refusal::canceled()));
        assert_eq!(error.wire(), None);
    }
}

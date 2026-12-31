// SPDX-License-Identifier: MIT
//! Throttle-aware retry for a generated client's own transport.
//!
//! A platform limiter refuses a call before its handler runs and names when to
//! come back. The call types of `api-bones-sdk`, `api-bones-page` and
//! `api-bones-batch` already wait that out through
//! [`fetch_with_retry`](super::fetch_with_retry). A generated Connect client
//! built straight over a [`ClientTransport`] has no retry at all: the refusal
//! reaches its caller as an error. [`ThrottleRetryTransport`] gives such a
//! client the same policy, from the transport, since `connectrpc`'s generated
//! clients expose no interceptor chain.
//!
//! Only a refusal that provably ran nothing is repeated: a unary Connect call
//! answered `429 Too Many Requests` by a Connect error whose code is
//! `resource_exhausted`, with a `retry-after` (in the headers, or the unary
//! trailers Connect carries as `trailer-retry-after`). That is the one
//! refusal [`fetch_with_retry`](super::fetch_with_retry) treats as a throttle,
//! and like it the repeat does not depend on the method's idempotency. Every
//! other answer and every transport failure goes back to the caller as the
//! inner transport gave it.

use bytes::Bytes;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport, full_body};
use connectrpc::compression::CompressionRegistry;
use connectrpc::{ConnectError, ErrorCode, ErrorDetail, Protocol};
use core::time::Duration;
use http::{HeaderValue, Method, Request, Response, StatusCode};
use http_body::Body;
use http_body_util::{BodyExt as _, Either, Full, Limited};
use serde::Deserialize as _;

use super::retry_eligibility::{
    Stop, THROTTLE_RETRIES, backoff_policy, next_wait, no_jitter, random_sample,
    state_whole_seconds,
};
use super::retry_eligibility::{note_throttle_retry, throttle_wait};
use super::{ConnectCode, SendsThrough};

/// The header a Connect client states its call's remaining time in.
const CONNECT_TIMEOUT: &str = "connect-timeout-ms";

/// The name a unary Connect answer carries its `retry-after` trailer under.
const TRAILER_RETRY_AFTER: &str = "trailer-retry-after";

/// The most bytes of a `429` body read to learn its code, compressed or not.
const MAX_REFUSAL_BYTES: usize = 4 * 1024 * 1024;

/// The most digits `connect-timeout-ms` may carry.
const MAX_TIMEOUT_DIGITS: usize = 10;

/// A [`ClientTransport`] that waits out a throttle and sends the call again.
///
/// A unary Connect call refused as throttled is sent again after the wait the
/// server named plus a jittered exponential backoff, up to three repeats, the
/// same schedule as [`fetch_with_retry`](super::fetch_with_retry):
///
/// - a wait past five seconds is not taken: the refusal goes back to the
///   caller, its `retry-after` rewritten as whole seconds, rounded up;
/// - a refusal still standing after the last repeat goes back the same way;
/// - a wait that would reach the deadline the call stated in
///   `connect-timeout-ms` is not slept: the last refusal goes back the same
///   way at once, and every repeat states only the time the call has left;
/// - a due repeat on a host with no secure random source to jitter its wait
///   ends the call as `failed_precondition`, never sent unjittered.
///
/// A refusal may be compressed with gzip or zstd. A refusal with no
/// `retry-after`, a `429` that is not a Connect `resource_exhausted` error (an
/// ingress limiter's page, say, or a body that does not unpack within the size
/// cap), any other answer, any transport failure, and every streaming call
/// pass through unchanged; a streaming request body is never buffered.
///
/// Each repeat is announced first by a `warn` event on target
/// `api_bones::connect::throttle_retry` (`event = "connect.throttle_retry"`),
/// emitted in the caller's task and span: `procedure`, `attempt` (from one),
/// `retry_after_ms`, `wait_ms`, and the refusal's `x-request-id` as
/// `request_id` when it carried one.
///
/// Wrap it outermost, so every repeat passes through the wrapped transports
/// again. A call made through an `api-bones-sdk` call type already retries a
/// throttle: a transport it sends through needs no wrapper, and one would
/// repeat each of its attempts.
///
/// The inner transport's error type must be able to carry a [`ConnectError`]
/// (the stock HTTP clients' is one).
#[derive(Clone)]
pub struct ThrottleRetryTransport<T> {
    inner: T,
}

impl<T> ThrottleRetryTransport<T> {
    /// Wrap `inner`.
    #[must_use]
    pub fn new(inner: T) -> Self {
        Self { inner }
    }
}

impl<T: SendsThrough> SendsThrough for ThrottleRetryTransport<T> {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        self.inner.sends_through(visit);
    }
}

impl<T> ClientTransport for ThrottleRetryTransport<T>
where
    T: ClientTransport,
    T::Error: From<ConnectError>,
    <T::ResponseBody as Body>::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    type ResponseBody = Either<Full<Bytes>, T::ResponseBody>;
    type Error = T::Error;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        if !is_unary(&request) {
            let sent = self.inner.send(request);
            return Box::pin(async move { Ok(sent.await?.map(Either::Right)) });
        }
        Box::pin(send_throttled(self.inner.clone(), request, random_sample))
    }
}

/// Whether `request` is a unary Connect call: a Connect GET, or a POST in a
/// Connect unary content type. Only its body is whole, so only it is replayed.
fn is_unary(request: &Request<ClientBody>) -> bool {
    if request.method() == Method::GET {
        return true;
    }
    request.method() == Method::POST
        && Protocol::detect(request.headers())
            .is_some_and(|found| found.protocol == Protocol::Connect && !found.is_streaming)
}

/// The time the caller gave the call, as `connect-timeout-ms` states it.
fn stated_timeout(request: &http::request::Parts) -> Option<Duration> {
    let value = request.headers.get(CONNECT_TIMEOUT)?.to_str().ok()?;
    if value.is_empty()
        || value.len() > MAX_TIMEOUT_DIGITS
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok().map(Duration::from_millis)
}

/// Read `response` as a refusal: the wait it names when it is a throttle.
///
/// Only a `429` in JSON that names a wait has its body read; it is handed on
/// as received, still compressed. Every other answer is untouched.
async fn read_refusal<B>(
    response: Response<B>,
) -> Result<(Response<Either<Full<Bytes>, B>>, Option<Duration>), ConnectError>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let headers = response.headers();
    let named = headers
        .get(http::header::RETRY_AFTER)
        .or_else(|| headers.get(TRAILER_RETRY_AFTER))
        .filter(|_| {
            response.status() == StatusCode::TOO_MANY_REQUESTS
                && headers
                    .get(http::header::CONTENT_TYPE)
                    .is_some_and(|found| found.as_bytes().starts_with(b"application/json"))
        })
        .cloned();
    let Some(named) = named else {
        return Ok((response.map(Either::Right), None));
    };
    let (parts, body) = response.into_parts();
    let encoding = parts
        .headers
        .get(http::header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let payload = Limited::new(body, MAX_REFUSAL_BYTES)
        .collect()
        .await
        .map_err(|error| ConnectError::unavailable(format!("unreadable refusal: {error}")))?
        .to_bytes();
    let body = unpacked(encoding.as_deref(), &payload);
    let mut refusal = refusal_of(&body);
    refusal
        .response_headers_mut()
        .insert(http::header::RETRY_AFTER, named);
    let response = Response::from_parts(parts, Either::Left(Full::new(payload)));
    let wait = throttle_wait(&refusal);
    Ok((response, wait))
}

/// `payload` with its content encoding undone, never past
/// [`MAX_REFUSAL_BYTES`]. A body that does not unpack is returned as it came:
/// compressed bytes state no code, and a transport that already decompressed
/// the body (a browser's fetch) leaves plain JSON under the encoding's name.
fn unpacked(encoding: Option<&str>, payload: &Bytes) -> Bytes {
    encoding
        .and_then(|encoding| {
            CompressionRegistry::default()
                .decompress_with_limit(encoding, payload.clone(), MAX_REFUSAL_BYTES)
                .ok()
        })
        .unwrap_or_else(|| payload.clone())
}

/// The refusal a Connect error body states: its code, `Unknown` when it states
/// none, and every detail it can read.
fn refusal_of(body: &[u8]) -> ConnectError {
    let stated = serde_json::from_slice::<serde_json::Value>(body).unwrap_or_default();
    let code = stated
        .get("code")
        .and_then(serde_json::Value::as_str)
        .and_then(|code| code.parse::<ConnectCode>().ok())
        .map_or(ErrorCode::Unknown, ErrorCode::from);
    let mut refusal = ConnectError::new(code, "");
    refusal.details = stated
        .get("details")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|detail| ErrorDetail::deserialize(detail).ok())
        .collect();
    refusal
}

/// A throttling refusal going back to the caller, naming its wait in the
/// `retry-after` header as whole seconds, rounded up.
fn handed_back<B>(mut response: Response<B>, wait: Duration) -> Response<B> {
    state_whole_seconds(response.headers_mut(), wait);
    response
}

async fn send_throttled<T>(
    inner: T,
    request: Request<ClientBody>,
    draw: impl Fn() -> Result<f64, api_bones_rt::NoRandomSource>,
) -> Result<Response<Either<Full<Bytes>, T::ResponseBody>>, T::Error>
where
    T: ClientTransport,
    T::Error: From<ConnectError>,
    <T::ResponseBody as Body>::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let started = api_bones_rt::Instant::now();
    let (mut parts, body) = request.into_parts();
    let payload: Bytes = body.collect().await.map_err(T::Error::from)?.to_bytes();
    let deadline = stated_timeout(&parts).and_then(|timeout| started.checked_add(timeout));
    let procedure = parts.uri.path().trim_start_matches('/').to_owned();
    let policy = backoff_policy(0);
    let mut attempt = 0_u8;
    loop {
        let sent = Request::from_parts(parts.clone(), full_body(payload.clone()));
        let response = inner.send(sent).await?;
        let (response, server_wait) = read_refusal(response).await.map_err(T::Error::from)?;
        let Some(server_wait) = server_wait else {
            return Ok(response);
        };
        if attempt >= THROTTLE_RETRIES {
            return Ok(handed_back(response, server_wait));
        }
        let jitter = draw().map_err(|refusal| T::Error::from(no_jitter(refusal)))?;
        let wait = match next_wait(&policy, attempt, server_wait, deadline, jitter) {
            Ok(wait) => wait,
            Err(Stop::PastDeadline | Stop::TooLong) => {
                return Ok(handed_back(response, server_wait));
            }
        };
        note_throttle_retry(
            Some(&procedure),
            attempt,
            server_wait,
            wait,
            response.headers(),
        );
        drop(response);
        api_bones_rt::sleep(wait).await;
        attempt += 1;
        if let Some(at) = deadline {
            let left = at.saturating_duration_since(api_bones_rt::Instant::now());
            let millis = u64::try_from(left.as_millis()).unwrap_or(u64::MAX).max(1);
            parts
                .headers
                .insert(CONNECT_TIMEOUT, HeaderValue::from(millis));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::super::PlanRequirement;
    use super::super::test_capture::{self as capture, assert_repeats_in_caller_span};
    use super::*;

    type Body = Full<Bytes>;

    /// What one send carried.
    #[derive(Debug, Clone)]
    struct Sent {
        at: api_bones_rt::Instant,
        timeout: Option<String>,
        body: Bytes,
        method: Method,
    }

    /// Answers each send with the next scripted response and records it.
    #[derive(Clone)]
    struct Script {
        answers: Arc<Mutex<VecDeque<Response<Body>>>>,
        sent: Arc<Mutex<Vec<Sent>>>,
    }

    impl Script {
        fn new(answers: Vec<Response<Body>>) -> Self {
            Self {
                answers: Arc::new(Mutex::new(answers.into())),
                sent: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn sent(&self) -> Vec<Sent> {
            self.sent.lock().expect("recorder").clone()
        }
    }

    impl ClientTransport for Script {
        type ResponseBody = Body;
        type Error = ConnectError;

        fn send(
            &self,
            request: Request<ClientBody>,
        ) -> BoxFuture<'static, Result<Response<Body>, ConnectError>> {
            let script = self.clone();
            Box::pin(async move {
                let (parts, body) = request.into_parts();
                let body = body.collect().await?.to_bytes();
                script.sent.lock().expect("recorder").push(Sent {
                    at: api_bones_rt::Instant::now(),
                    timeout: parts
                        .headers
                        .get(CONNECT_TIMEOUT)
                        .map(|value| value.to_str().expect("ascii").to_owned()),
                    body,
                    method: parts.method,
                });
                let next = script.answers.lock().expect("script").pop_front();
                Ok(next.expect("script ran out"))
            })
        }
    }

    fn answer(status: StatusCode, headers: &[(&str, &str)]) -> Response<Body> {
        let mut response = Response::builder()
            .status(status)
            .header("content-type", "application/json");
        for (name, value) in headers {
            response = response.header(*name, *value);
        }
        response
            .body(Full::new(Bytes::from_static(
                b"{\"code\":\"resource_exhausted\"}",
            )))
            .expect("a response")
    }

    fn ok() -> Response<Body> {
        answer(StatusCode::OK, &[])
    }

    fn throttled(retry_after: &str) -> Response<Body> {
        answer(
            StatusCode::TOO_MANY_REQUESTS,
            &[("retry-after", retry_after)],
        )
    }

    fn unary(timeout_ms: Option<&str>) -> Request<ClientBody> {
        let mut request = Request::post("http://svc.test/pkg.v1.Svc/Charge")
            .header("content-type", "application/proto");
        if let Some(timeout) = timeout_ms {
            request = request.header(CONNECT_TIMEOUT, timeout);
        }
        request
            .body(full_body(Bytes::from_static(b"the message")))
            .expect("a request")
    }

    async fn send(
        script: &Script,
        request: Request<ClientBody>,
    ) -> Result<Response<Either<Full<Bytes>, Body>>, ConnectError> {
        ThrottleRetryTransport::new(script.clone())
            .send(request)
            .await
    }

    fn retry_after<B>(response: &Response<B>) -> &str {
        response
            .headers()
            .get("retry-after")
            .expect("a retry-after")
            .to_str()
            .expect("ascii")
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_is_not_a_throttle_is_returned_after_one_send() {
        for status in [StatusCode::OK, StatusCode::SERVICE_UNAVAILABLE] {
            let script = Script::new(vec![answer(status, &[("retry-after", "1")])]);
            let response = send(&script, unary(None)).await.expect("answered");
            assert_eq!(response.status(), status);
            assert_eq!(script.sent().len(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttle_is_sent_again_with_the_same_message_after_its_wait() {
        let script = Script::new(vec![throttled("1"), ok()]);
        let started = api_bones_rt::Instant::now();
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::OK);
        let sent = script.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|one| one.body == "the message"));
        let gap = sent[1].at.saturating_duration_since(started);
        // The server's second plus the first backoff step of up to 100 ms.
        assert!(
            gap >= Duration::from_secs(1) && gap <= Duration::from_millis(1100),
            "{gap:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_429_that_is_not_a_connect_throttle_passes_through() {
        for (content_type, body) in [
            ("text/html", "<h1>Too Many Requests</h1>"),
            ("application/json", "{\"message\":\"slow down\"}"),
            ("application/json", "{\"code\":\"unavailable\"}"),
            ("application/json", "not json"),
        ] {
            let refused = Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("content-type", content_type)
                .header("retry-after", "0")
                .body(Full::new(Bytes::from_static(body.as_bytes())))
                .expect("a response");
            let script = Script::new(vec![refused]);
            let response = send(&script, unary(None)).await.expect("answered");
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(script.sent().len(), 1, "{content_type} {body}");
            let handed = response.into_body().collect().await.expect("body");
            assert_eq!(handed.to_bytes(), body);
        }
    }

    const REFUSAL: &[u8] = b"{\"code\":\"resource_exhausted\"}";

    fn encoded(encoding: &str, body: Bytes) -> Response<Body> {
        let mut response = throttled("0");
        response.headers_mut().insert(
            http::header::CONTENT_ENCODING,
            HeaderValue::from_str(encoding).expect("a header value"),
        );
        *response.body_mut() = Full::new(body);
        response
    }

    fn compressed(encoding: &str, body: &[u8]) -> Bytes {
        CompressionRegistry::default()
            .compress(encoding, body)
            .expect("compresses")
    }

    #[tokio::test(start_paused = true)]
    async fn a_compressed_throttle_is_sent_again() {
        for encoding in ["gzip", "zstd"] {
            let refused = encoded(encoding, compressed(encoding, REFUSAL));
            let script = Script::new(vec![refused, ok()]);
            let response = send(&script, unary(None)).await.expect("answered");
            assert_eq!(response.status(), StatusCode::OK, "{encoding}");
            assert_eq!(script.sent().len(), 2, "{encoding}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_compressed_throttle_handed_back_is_as_received() {
        let wire = compressed("zstd", REFUSAL);
        let mut refused = encoded("zstd", wire.clone());
        refused
            .headers_mut()
            .insert(http::header::RETRY_AFTER, HeaderValue::from_static("6"));
        let script = Script::new(vec![refused]);
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.headers()["content-encoding"], "zstd");
        let handed = response.into_body().collect().await.expect("body");
        assert_eq!(handed.to_bytes(), wire);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_that_does_not_unpack_within_the_cap_passes_through() {
        let mut oversize = REFUSAL.to_vec();
        oversize.resize(MAX_REFUSAL_BYTES + 1, b' ');
        for encoding in ["gzip", "zstd"] {
            for wire in [
                compressed(encoding, &oversize),
                Bytes::from_static(b"not a compressed stream"),
            ] {
                let script = Script::new(vec![encoded(encoding, wire.clone())]);
                let response = send(&script, unary(None)).await.expect("answered");
                assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
                assert_eq!(script.sent().len(), 1, "{encoding}");
                let handed = response.into_body().collect().await.expect("body");
                assert_eq!(handed.to_bytes(), wire);
            }
        }
    }

    fn refused_for(requirement: &PlanRequirement) -> Response<Body> {
        let body = serde_json::json!({
            "code": "resource_exhausted",
            "details": [requirement.to_detail()],
        });
        Response::builder()
            .status(StatusCode::TOO_MANY_REQUESTS)
            .header("content-type", "application/json")
            .header("retry-after", "0")
            .body(Full::new(Bytes::from(body.to_string())))
            .expect("a response")
    }

    #[tokio::test(start_paused = true)]
    async fn a_plan_refusal_is_sent_once() {
        let requirement = PlanRequirement::limit_reached("scheduling", "seats", 5, 5);
        let script = Script::new(vec![refused_for(&requirement)]);
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(script.sent().len(), 1);
    }

    /// Sends a unary call answered `refusal` then OK, and expects one repeat.
    async fn assert_repeated_once(refusal: Response<Body>) {
        let script = Script::new(vec![refusal, ok()]);
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(script.sent().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_with_a_malformed_requirement_is_sent_once() {
        let nameless = PlanRequirement::limit_reached("", "seats", 5, 5);
        let script = Script::new(vec![refused_for(&nameless)]);
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(script.sent().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_429_without_a_usable_retry_after_is_not_sent_again() {
        for headers in [&[][..], &[("retry-after", "soon")][..]] {
            let script = Script::new(vec![answer(StatusCode::TOO_MANY_REQUESTS, headers)]);
            let response = send(&script, unary(None)).await.expect("answered");
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(script.sent().len(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttle_still_standing_after_three_repeats_is_handed_back() {
        let script = Script::new((0..4).map(|_| throttled("0")).collect());
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after(&response), "0");
        assert_eq!(script.sent().len(), 4);
        let body = response.into_body().collect().await.expect("body");
        assert_eq!(body.to_bytes(), "{\"code\":\"resource_exhausted\"}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_repeated_throttle_emits_an_event_in_the_callers_span() {
        use tracing::Instrument as _;
        let (events, _guard) = capture::Events::record();
        let mut first = throttled("1");
        first
            .headers_mut()
            .insert("x-request-id", HeaderValue::from_static("req-7"));
        let script = Script::new(vec![first, throttled("0"), ok()]);
        let response = send(&script, unary(None))
            .instrument(tracing::info_span!("caller"))
            .await
            .expect("answered");
        assert_eq!(response.status(), StatusCode::OK);
        let seen = events.throttle_retries();
        assert_repeats_in_caller_span(&seen, Some("pkg.v1.Svc/Charge"), ["1000", "0"]);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_emitted_when_no_throttle_is_repeated() {
        let (events, _guard) = capture::Events::record();
        send(&Script::new(vec![ok()]), unary(None))
            .await
            .expect("answered");
        // A throttle handed back for its long wait is never waited for.
        let script = Script::new(vec![throttled("6")]);
        send(&script, unary(None)).await.expect("answered");
        // A throttle that would pass the deadline is handed back unwaited.
        let script = Script::new(vec![throttled("3")]);
        send(&script, unary(Some("500"))).await.expect("answered");
        // A streaming call is never repeated.
        let script = Script::new(vec![throttled("0")]);
        let stream = Request::post("http://svc.test/pkg.v1.Svc/Watch")
            .header("content-type", "application/connect+proto")
            .body(full_body(Bytes::from_static(b"frames")))
            .expect("a request");
        send(&script, stream).await.expect("answered");
        assert!(events.throttle_retries().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_throttle_handed_back_after_the_last_repeat_is_not_announced_again() {
        let (events, _guard) = capture::Events::record();
        let script = Script::new((0..4).map(|_| throttled("0")).collect());
        send(&script, unary(None)).await.expect("answered");
        let attempts = events.throttle_attempts();
        assert_eq!(attempts, ["1", "2", "3"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_past_five_seconds_is_handed_back_without_sleeping() {
        let script = Script::new(vec![throttled("6")]);
        let started = api_bones_rt::Instant::now();
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after(&response), "6");
        assert_eq!(script.sent().len(), 1);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_in_the_unary_trailers_is_honoured_and_handed_back_as_a_header() {
        let script = Script::new(vec![answer(
            StatusCode::TOO_MANY_REQUESTS,
            &[(TRAILER_RETRY_AFTER, "6")],
        )]);
        let response = send(&script, unary(None)).await.expect("answered");
        assert_eq!(retry_after(&response), "6");
        assert_eq!(script.sent().len(), 1);

        assert_repeated_once(answer(
            StatusCode::TOO_MANY_REQUESTS,
            &[(TRAILER_RETRY_AFTER, "0")],
        ))
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_that_reaches_the_deadline_hands_back_the_refusal_without_sleeping() {
        let script = Script::new(vec![throttled("3")]);
        let started = api_bones_rt::Instant::now();
        let response = send(&script, unary(Some("500"))).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after(&response), "3");
        assert_eq!(script.sent().len(), 1);
        assert_eq!(started.elapsed(), Duration::ZERO);
        let body = response.into_body().collect().await.expect("body");
        assert_eq!(body.to_bytes(), REFUSAL);
    }

    #[tokio::test(start_paused = true)]
    async fn a_spent_budget_hands_back_the_last_refusal_within_the_deadline() {
        let script = Script::new(vec![throttled("1"), throttled("3")]);
        let started = api_bones_rt::Instant::now();
        let response = send(&script, unary(Some("2000"))).await.expect("answered");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after(&response), "3");
        assert_eq!(script.sent().len(), 2);
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_repeat_states_only_the_time_the_call_has_left() {
        let script = Script::new(vec![throttled("1"), ok()]);
        send(&script, unary(Some("4000"))).await.expect("answered");
        let sent = script.sent();
        assert_eq!(sent[0].timeout.as_deref(), Some("4000"));
        let left: u64 = sent[1]
            .timeout
            .as_deref()
            .expect("restated")
            .parse()
            .expect("millis");
        assert!((2900..=3000).contains(&left), "{left} ms left");
    }

    #[tokio::test(start_paused = true)]
    async fn a_streaming_call_passes_through_unbuffered_and_unrepeated() {
        for content_type in ["application/connect+proto", "application/grpc"] {
            let script = Script::new(vec![throttled("0")]);
            let request = Request::post("http://svc.test/pkg.v1.Svc/Watch")
                .header("content-type", content_type)
                .body(full_body(Bytes::from_static(b"frames")))
                .expect("a request");
            let response = send(&script, request).await.expect("answered");
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(script.sent().len(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_connect_get_is_sent_again() {
        let script = Script::new(vec![throttled("0"), ok()]);
        let request = Request::get("http://svc.test/pkg.v1.Svc/Get?connect=v1&message=AA")
            .body(full_body(Bytes::new()))
            .expect("a request");
        send(&script, request).await.expect("answered");
        let sent = script.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|one| one.method == Method::GET));
    }

    #[tokio::test(start_paused = true)]
    async fn a_due_repeat_without_randomness_is_refused() {
        let script = Script::new(vec![throttled("0")]);
        let refused = send_throttled(script.clone(), unary(None), || {
            Err(api_bones_rt::NoRandomSource)
        })
        .await
        .expect_err("no jitter source");
        assert_eq!(refused.code, ErrorCode::FailedPrecondition);
        assert_eq!(script.sent().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_repeat_refused_for_want_of_jitter_is_not_announced() {
        let (events, _guard) = capture::Events::record();
        let script = Script::new(vec![throttled("0")]);
        send_throttled(script, unary(None), || Err(api_bones_rt::NoRandomSource))
            .await
            .expect_err("no jitter source");
        assert!(events.throttle_retries().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_body_is_a_connect_error_and_nothing_is_sent() {
        let script = Script::new(vec![]);
        let body = Limited::new(full_body(Bytes::from_static(b"abcdef")), 1)
            .map_err(|error| ConnectError::internal(error.to_string()))
            .boxed();
        let request = Request::post("http://svc.test/pkg.v1.Svc/Charge")
            .header("content-type", "application/proto")
            .body(body)
            .expect("a request");
        let refused = send(&script, request).await.expect_err("unreadable");
        assert_eq!(refused.code, ErrorCode::Internal);
        assert!(script.sent().is_empty());
    }

    #[test]
    fn a_malformed_timeout_states_no_deadline() {
        for value in ["", "-1", "1.5", "12345678901", "soon"] {
            let (parts, ()) = Request::post("http://svc.test/")
                .header(CONNECT_TIMEOUT, value)
                .body(())
                .expect("a request")
                .into_parts();
            assert_eq!(stated_timeout(&parts), None, "{value:?}");
        }
    }

    #[test]
    fn it_reports_the_transport_it_sends_through() {
        struct Leaf;
        impl SendsThrough for Leaf {
            fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
                visit(self);
            }
        }
        let mut seen = 0;
        ThrottleRetryTransport::new(Leaf).sends_through(&mut |through| {
            seen += usize::from(through.is::<Leaf>());
        });
        assert_eq!(seen, 1);
    }
}

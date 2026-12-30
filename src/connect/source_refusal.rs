// SPDX-License-Identifier: MIT
//! A refusal a credential source means its caller to see.
//!
//! A source that fails is answered with a fixed refusal, so none of its text
//! reaches the caller. A source that wants the caller to read its refusal
//! marks it with [`source_refusal`]. The credential read that honours the mark
//! replaces it, so a refusal is honoured once: a source that returns the error
//! of a call it made itself is answered with the fixed refusal again.
//!
//! The mark is the error's cause. It never travels on the wire: a server
//! cannot set it.

use connectrpc::ConnectError;
use core::fmt;
use http::HeaderMap;
use http::header::RETRY_AFTER;
use std::error::Error;

use super::retry_after::{RetryInfo, has_retry_info};
use super::retry_eligibility::named_wait;

/// The cause a source sets.
#[derive(Debug)]
struct SourceRefusal;

/// The cause the read that honoured a [`SourceRefusal`] leaves.
#[derive(Debug)]
struct HonouredRefusal;

impl fmt::Display for SourceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the credential source refused the call")
    }
}

impl fmt::Display for HonouredRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&SourceRefusal, f)
    }
}

impl Error for SourceRefusal {}

impl Error for HonouredRefusal {}

fn caused_by<E: Error + 'static>(error: &ConnectError) -> bool {
    Error::source(error).is_some_and(<dyn Error + 'static>::is::<E>)
}

/// `error` as the refusal a credential source means its caller to see.
///
/// The code, the message and the details are kept. The cause, the response
/// headers and the trailers are dropped; a wait named only by a `Retry-After`
/// header becomes a `google.rpc.RetryInfo` detail first.
///
/// A call ends with the refusal as it is: it is never retried, renews no
/// credential and tells the host of no ended session.
#[must_use]
pub fn source_refusal(mut error: ConnectError) -> ConnectError {
    let named = error
        .response_headers()
        .get(RETRY_AFTER)
        .or_else(|| error.trailers().get(RETRY_AFTER))
        .and_then(named_wait);
    if let Some(wait) = named
        && !has_retry_info(&error)
    {
        error = error.with_detail(RetryInfo::new(wait).to_detail());
    }
    error.set_response_headers(HeaderMap::new());
    error.set_trailers(HeaderMap::new());
    error.with_source(SourceRefusal)
}

/// Whether a source marked `error` with [`source_refusal`] and no read has
/// honoured it yet.
#[must_use]
pub fn is_source_refusal(error: &ConnectError) -> bool {
    caused_by::<SourceRefusal>(error)
}

/// Whether `error` is a source's refusal that a credential read has honoured.
#[must_use]
pub fn is_honoured_refusal(error: &ConnectError) -> bool {
    caused_by::<HonouredRefusal>(error)
}

/// Honour the mark of `error`, for the read of a credential source.
///
/// # Errors
/// `error` unchanged when no source marked it, an already honoured refusal
/// included.
#[doc(hidden)]
pub fn honour_source_refusal(error: ConnectError) -> Result<ConnectError, ConnectError> {
    if is_source_refusal(&error) {
        Ok(error.with_source(HonouredRefusal))
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::{
        LocalPeerRefusal, fetch_with_retry, is_local_peer_refusal, is_replayable_transport_failure,
        retry_after, with_retry_after,
    };
    use connectrpc::ErrorCode;
    use core::time::Duration;
    use http::HeaderValue;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn honoured(error: ConnectError) -> ConnectError {
        honour_source_refusal(source_refusal(error)).expect("marked")
    }

    #[test]
    fn a_marked_refusal_keeps_what_it_says() {
        let refusal = source_refusal(
            ConnectError::permission_denied("sign in again")
                .with_detail(RetryInfo::new(Duration::from_secs(3)).to_detail()),
        );
        assert_eq!(refusal.code, ErrorCode::PermissionDenied);
        assert_eq!(refusal.message.as_deref(), Some("sign in again"));
        assert_eq!(refusal.details.len(), 1);
        assert!(is_source_refusal(&refusal));
        assert!(!is_honoured_refusal(&refusal));
    }

    #[test]
    fn marking_drops_the_cause_the_headers_and_the_trailers() {
        let mut error = ConnectError::unavailable("down").with_source(LocalPeerRefusal::new());
        error
            .response_headers_mut()
            .insert("x-own", HeaderValue::from_static("a"));
        error
            .trailers_mut()
            .insert("x-own", HeaderValue::from_static("b"));
        let refusal = source_refusal(error);
        assert!(!is_local_peer_refusal(&refusal));
        assert!(refusal.response_headers().is_empty());
        assert!(refusal.trailers().is_empty());
    }

    #[test]
    fn a_wait_named_only_by_a_header_becomes_a_detail() {
        let mut error = ConnectError::resource_exhausted("slow down");
        error
            .response_headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("7"));
        let refusal = source_refusal(error);
        assert_eq!(retry_after(&refusal), Some(Duration::from_secs(7)));
        assert_eq!(refusal.details.len(), 1);

        let stated = source_refusal(with_retry_after(
            ConnectError::resource_exhausted("slow down"),
            Duration::from_secs(2),
        ));
        assert_eq!(retry_after(&stated), Some(Duration::from_secs(2)));
        assert_eq!(stated.details.len(), 1);
    }

    #[test]
    fn a_mark_is_honoured_once() {
        let refusal = honoured(ConnectError::unauthenticated("signed out"));
        assert!(is_honoured_refusal(&refusal));
        assert!(!is_source_refusal(&refusal));
        let again = honour_source_refusal(refusal.clone()).expect_err("honoured already");
        assert!(is_honoured_refusal(&again));
        assert!(is_honoured_refusal(&refusal));
    }

    #[test]
    fn an_unmarked_error_is_not_honoured() {
        let error = ConnectError::unavailable("down");
        assert!(!is_source_refusal(&error));
        assert!(honour_source_refusal(error).is_err());
    }

    #[test]
    fn an_honoured_refusal_is_no_replayable_transport_failure() {
        let refusal = honoured(ConnectError::unavailable("write: broken pipe"));
        assert!(!is_replayable_transport_failure(&refusal));
    }

    #[tokio::test]
    async fn an_honoured_refusal_is_fetched_once() {
        for refusal in [
            ConnectError::unavailable("down"),
            with_retry_after(
                ConnectError::resource_exhausted("slow down"),
                Duration::from_secs(1),
            ),
        ] {
            let fetched = AtomicUsize::new(0);
            let refusal = honoured(refusal);
            let code = refusal.code;
            let answer: Result<(), _> = fetch_with_retry(
                || {
                    fetched.fetch_add(1, Ordering::SeqCst);
                    let refusal = refusal.clone();
                    async move { Err(refusal) }
                },
                2,
                None,
            )
            .await;
            let error = answer.expect_err("refused");
            assert_eq!(error.code, code);
            assert!(is_honoured_refusal(&error));
            assert_eq!(fetched.load(Ordering::SeqCst), 1);
        }
    }
}

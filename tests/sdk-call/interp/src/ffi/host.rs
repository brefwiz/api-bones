// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The host of the ffi backend: the caller, credential source and tracer the
//! `host.*` ops of a program drive, answering every call the FFI clients make
//! back into the host.
//!
//! One state serves every client the backend opens. It is never held across
//! an await: the credential read sleeps on the calling thread, which the core
//! already reads off its async workers.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use api_bones_sdk::{SpanStarted, Traceparent};
use api_bones_sdk_ffi::{FfiError, FfiHost};
use buffa::Message as _;
use connectrpc::ConnectError;

use crate::{HostSeen, SpanRecord};
use api_bones_sdk_testkit::program::{Identity, SourceMode};
use api_bones_sdk_testkit::wire::boundary as bpb;

/// What the credential source answers when the server refused the last
/// credential.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OnRefresh {
    /// The credential it already holds.
    Unchanged,
    /// The same caller, renewed.
    Renew,
    /// Another caller, renewed.
    Another(Identity),
}

#[derive(Debug)]
struct State {
    identity: Identity,
    bearer: Option<String>,
    anonymous: bool,
    delay_ms: u64,
    broken: bool,
    on_refresh: OnRefresh,
    change_before_send: Option<String>,
    reads: u64,
    refreshes: u64,
    told: u64,
    records: bool,
    spans: Vec<SpanRecord>,
    span_texts: Vec<String>,
    /// The header the source answers beside its own.
    extra_header: Option<String>,
    /// The `baggage` text the caller's calls carry.
    baggage: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            identity: Identity {
                subject: String::new(),
                org: String::new(),
            },
            bearer: None,
            anonymous: false,
            delay_ms: 0,
            broken: false,
            on_refresh: OnRefresh::Renew,
            change_before_send: None,
            reads: 0,
            refreshes: 0,
            told: 0,
            records: true,
            spans: Vec::new(),
            span_texts: Vec::new(),
            extra_header: None,
            baggage: None,
        }
    }
}

/// The host every client of the ffi backend calls back into.
#[derive(Debug, Default)]
pub(super) struct SharedHost {
    state: Mutex<State>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The `authorization` a caller answers when its step names none, in the
/// fixture's grammar.
fn default_bearer(identity: &Identity) -> String {
    format!("Bearer bones:{}:{}", identity.subject, identity.org)
}

/// The `bones.sdk.v1.CredentialAnswer` bytes of a caller.
fn credential_answer(
    identity: &Identity,
    bearer: Option<&str>,
    extra_header: Option<&str>,
) -> Vec<u8> {
    bpb::CredentialAnswer {
        answer: Some(bpb::credential_answer::Answer::Credential(Box::new(
            bpb::Credential {
                subject: identity.subject.clone(),
                org: identity.org.clone(),
                headers: bearer
                    .map(|value| ("authorization".to_owned(), value.to_owned()))
                    .into_iter()
                    .chain(
                        extra_header
                            .map(|name| (name.to_owned(), "from-the-credential".to_owned())),
                    )
                    .collect(),
                ..bpb::Credential::default()
            },
        ))),
        ..bpb::CredentialAnswer::default()
    }
    .encode_to_vec()
}

fn refused(error: ConnectError) -> FfiError {
    FfiError::from(api_bones_sdk::Error::from(error))
}

impl SharedHost {
    /// A host of a caller with an empty credential, recording spans.
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Switches the caller and signs it in.
    pub(super) fn caller(&self, identity: Identity, bearer: Option<&str>) {
        let mut state = locked(&self.state);
        state.bearer = Some(bearer.map_or_else(|| default_bearer(&identity), str::to_owned));
        state.identity = identity;
        state.change_before_send = None;
        state.broken = false;
        state.anonymous = false;
    }

    /// The caller presents no credential.
    pub(super) fn anonymous_caller(&self) {
        locked(&self.state).anonymous = true;
    }

    /// Sets what the credential source does.
    pub(super) fn source(&self, mode: &SourceMode) {
        let mut state = locked(&self.state);
        match mode {
            SourceMode::AnswersAfter { ms } => state.delay_ms = *ms,
            SourceMode::Rejects | SourceMode::CannotAnswer | SourceMode::SignOut => {
                state.broken = true;
            }
            SourceMode::RefreshSame => state.on_refresh = OnRefresh::Unchanged,
            SourceMode::RefreshTo { subject, org } => {
                state.on_refresh = OnRefresh::Another(Identity {
                    subject: subject.clone(),
                    org: org.clone(),
                });
            }
            SourceMode::AnswersWithHeader { name } => {
                state.extra_header = Some(name.clone());
            }
            SourceMode::ChangesBeforeSend { subject, .. } => {
                state.change_before_send = Some(subject.clone());
            }
        }
    }

    /// Whether the tracer gives a span to each one the core starts.
    pub(super) fn tracer(&self, records: bool) {
        locked(&self.state).records = records;
    }

    /// Forgets what the host was told and asked, and the spans recorded.
    pub(super) fn forget(&self) {
        let mut state = locked(&self.state);
        state.told = 0;
        state.reads = 0;
        state.refreshes = 0;
        state.spans.clear();
        state.span_texts.clear();
    }

    /// What the host was told and asked.
    pub(super) fn seen(&self) -> HostSeen {
        let state = locked(&self.state);
        HostSeen {
            told: state.told,
            refreshed: state.refreshes,
        }
    }

    /// The caller is inside this baggage, or leaves it.
    pub(super) fn set_baggage(&self, text: Option<&str>) {
        locked(&self.state).baggage = text.map(str::to_owned);
    }

    /// The `baggage` text the caller is inside.
    pub(super) fn baggage(&self) -> Option<String> {
        locked(&self.state).baggage.clone()
    }

    /// What the tracer was handed for each span.
    pub(super) fn span_texts(&self) -> Vec<String> {
        locked(&self.state).span_texts.clone()
    }

    /// The spans the tracer recorded.
    pub(super) fn spans(&self) -> Vec<SpanRecord> {
        locked(&self.state).spans.clone()
    }
}

impl FfiHost for SharedHost {
    fn credential(&self, refresh: bool) -> Result<Vec<u8>, FfiError> {
        let delay = locked(&self.state).delay_ms;
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let mut state = locked(&self.state);
        if state.broken {
            return Err(refused(ConnectError::unavailable(
                "the credential source is down",
            )));
        }
        if refresh {
            state.refreshes += 1;
            match state.on_refresh.clone() {
                OnRefresh::Unchanged => {}
                OnRefresh::Renew => state.bearer = Some("Bearer refreshed".to_owned()),
                OnRefresh::Another(identity) => {
                    state.bearer = Some("Bearer refreshed".to_owned());
                    state.identity = identity;
                }
            }
            return Ok(credential_answer(
                &state.identity,
                state.bearer.as_deref(),
                state.extra_header.as_deref(),
            ));
        }
        let read = state.reads;
        state.reads += 1;
        let mut identity = state.identity.clone();
        if let Some(subject) = state.change_before_send.as_ref().filter(|_| read >= 1) {
            identity.subject.clone_from(subject);
        }
        Ok(credential_answer(
            &identity,
            state.bearer.as_deref(),
            state.extra_header.as_deref(),
        ))
    }

    fn anonymous(&self) -> bool {
        locked(&self.state).anonymous
    }

    fn unauthenticated(&self) {
        locked(&self.state).told += 1;
    }

    fn locale(&self) -> Option<String> {
        None
    }

    fn span_start(&self, start: Vec<u8>) -> Vec<u8> {
        let started = self.start(&start);
        bpb::SpanStarted {
            traceparent: started.traceparent,
            recording: started.recording,
            ..bpb::SpanStarted::default()
        }
        .encode_to_vec()
    }

    fn span_end(&self, end: Vec<u8>) {
        let Ok(wire) = bpb::SpanEnd::decode_from_slice(&end) else {
            return;
        };
        let status = match wire.status.as_known() {
            Some(bpb::span_end::Status::STATUS_OK) => "ok",
            Some(bpb::span_end::Status::STATUS_ERROR) => "error",
            _ => "unset",
        };
        let mut state = locked(&self.state);
        state.span_texts.push(format!("{wire:?}"));
        if let Some(span) = state
            .spans
            .iter_mut()
            .find(|span| span.traceparent == wire.traceparent)
        {
            span.status = Some(status.to_owned());
        }
    }
}

impl SharedHost {
    fn start(&self, bytes: &[u8]) -> SpanStarted {
        let mut state = locked(&self.state);
        if !state.records {
            return SpanStarted::default();
        }
        let Ok(wire) = bpb::SpanStart::decode_from_slice(bytes) else {
            return SpanStarted::default();
        };
        state.span_texts.push(format!("{wire:?}"));
        let parent = wire.parent.clone();
        let parsed = parent.as_deref().and_then(Traceparent::parse);
        let Ok(minted) = Traceparent::mint(parsed.as_ref()) else {
            return SpanStarted::default();
        };
        let traceparent = minted.to_string();
        state.spans.push(SpanRecord {
            name: wire.name.clone(),
            status: None,
            parent,
            traceparent: traceparent.clone(),
        });
        SpanStarted::recording(traceparent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(subject: &str) -> Identity {
        Identity {
            subject: subject.to_owned(),
            org: "acme".to_owned(),
        }
    }

    /// The credential a `CredentialAnswer` carries.
    fn credential_from(bytes: &[u8]) -> bpb::Credential {
        let answer = bpb::CredentialAnswer::decode_from_slice(bytes).expect("an answer");
        let Some(bpb::credential_answer::Answer::Credential(credential)) = answer.answer else {
            panic!("no credential in the answer");
        };
        *credential
    }

    fn answered(host: &SharedHost, refresh: bool) -> (String, Option<String>) {
        let credential = credential_from(&host.credential(refresh).expect("the source answers"));
        (
            credential.subject,
            credential.headers.get("authorization").cloned(),
        )
    }

    #[test]
    fn a_caller_answers_its_bearer_and_the_default_one() {
        let host = SharedHost::default();
        host.caller(who("ada"), None);
        assert_eq!(
            answered(&host, false),
            ("ada".to_owned(), Some("Bearer bones:ada:acme".to_owned()))
        );
        host.caller(who("bob"), Some("Bearer b"));
        assert_eq!(
            answered(&host, false),
            ("bob".to_owned(), Some("Bearer b".to_owned()))
        );
    }

    #[test]
    fn a_refresh_is_counted_and_renews_unless_the_source_keeps_its_credential() {
        let host = SharedHost::default();
        host.caller(who("ada"), None);
        assert_eq!(answered(&host, true).1.as_deref(), Some("Bearer refreshed"));
        host.source(&SourceMode::RefreshSame);
        host.caller(who("ada"), None);
        assert_eq!(
            answered(&host, true).1.as_deref(),
            Some("Bearer bones:ada:acme")
        );
        host.source(&SourceMode::RefreshTo {
            subject: "eve".to_owned(),
            org: "x".to_owned(),
        });
        assert_eq!(answered(&host, true).0, "eve");
        assert_eq!(host.seen().refreshed, 3);
    }

    #[test]
    fn a_source_that_changes_before_send_answers_another_subject_from_its_second_read() {
        let host = SharedHost::default();
        host.caller(who("ada"), None);
        host.source(&SourceMode::ChangesBeforeSend {
            subject: "eve".to_owned(),
            org: "x".to_owned(),
        });
        assert_eq!(answered(&host, false).0, "ada");
        assert_eq!(answered(&host, false).0, "eve");
    }

    #[test]
    fn forgetting_restarts_the_reads_and_a_sign_in_ends_the_identity_change() {
        let host = SharedHost::default();
        host.caller(who("ada"), None);
        assert_eq!(answered(&host, false).0, "ada");
        host.forget();
        host.source(&SourceMode::ChangesBeforeSend {
            subject: "eve".to_owned(),
            org: "x".to_owned(),
        });
        assert_eq!(answered(&host, false).0, "ada");
        assert_eq!(answered(&host, false).0, "eve");
        host.caller(who("ada"), None);
        assert_eq!(answered(&host, false).0, "ada");
    }

    #[test]
    fn a_broken_source_fails_closed_until_a_caller_signs_in() {
        let host = SharedHost::default();
        host.source(&SourceMode::SignOut);
        assert!(host.credential(false).is_err());
        host.caller(who("ada"), None);
        assert!(host.credential(false).is_ok());
    }

    #[test]
    fn the_host_counts_what_it_was_told_and_forgets_it() {
        let host = SharedHost::default();
        host.unauthenticated();
        host.unauthenticated();
        let _ = host.credential(true);
        assert_eq!(
            host.seen(),
            HostSeen {
                told: 2,
                refreshed: 1
            }
        );
        host.forget();
        assert_eq!(host.seen(), HostSeen::default());
    }

    #[test]
    fn an_anonymous_caller_is_anonymous_until_it_signs_in() {
        let host = SharedHost::default();
        assert!(!host.anonymous());
        host.anonymous_caller();
        assert!(host.anonymous());
        host.caller(who("ada"), None);
        assert!(!host.anonymous());
    }

    #[test]
    fn spans_are_recorded_with_their_parent_and_ended_with_their_status() {
        let host = SharedHost::default();
        let start = bpb::SpanStart {
            name: "a/B".to_owned(),
            ..bpb::SpanStart::default()
        }
        .encode_to_vec();
        let started =
            bpb::SpanStarted::decode_from_slice(&host.span_start(start)).expect("answers");
        assert!(started.recording);
        host.span_end(
            bpb::SpanEnd {
                traceparent: started.traceparent.clone(),
                status: bpb::span_end::Status::STATUS_ERROR.into(),
                ..bpb::SpanEnd::default()
            }
            .encode_to_vec(),
        );
        let spans = host.spans();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].status.as_deref(), Some("error"));
        assert_eq!(spans[0].traceparent, started.traceparent);
        host.forget();
        assert_eq!(host.spans(), [] as [SpanRecord; 0]);
    }

    #[test]
    fn a_silent_tracer_records_nothing_and_gives_no_span() {
        let host = SharedHost::default();
        host.tracer(false);
        let start = bpb::SpanStart {
            name: "a/B".to_owned(),
            ..bpb::SpanStart::default()
        }
        .encode_to_vec();
        let started =
            bpb::SpanStarted::decode_from_slice(&host.span_start(start)).expect("answers");
        assert!(!started.recording);
        assert_eq!(host.spans(), [] as [SpanRecord; 0]);
    }

    fn span_start_bytes(name: &str, parent: Option<&str>) -> Vec<u8> {
        bpb::SpanStart {
            name: name.to_owned(),
            parent: parent.map(str::to_owned),
            ..bpb::SpanStart::default()
        }
        .encode_to_vec()
    }

    fn ended(host: &SharedHost, traceparent: &str, status: bpb::span_end::Status) {
        host.span_end(
            bpb::SpanEnd {
                traceparent: traceparent.to_owned(),
                status: status.into(),
                ..bpb::SpanEnd::default()
            }
            .encode_to_vec(),
        );
    }

    #[test]
    fn every_broken_mode_fails_the_credential_read() {
        for mode in [
            SourceMode::Rejects,
            SourceMode::CannotAnswer,
            SourceMode::SignOut,
        ] {
            let host = SharedHost::default();
            host.caller(who("ada"), None);
            host.source(&mode);
            assert!(host.credential(false).is_err(), "{mode:?}");
            assert!(host.credential(true).is_err(), "{mode:?}");
        }
    }

    #[test]
    fn a_slow_source_answers_after_its_delay() {
        let host = SharedHost::new();
        host.caller(who("ada"), None);
        host.source(&SourceMode::AnswersAfter { ms: 30 });
        let started = std::time::Instant::now();
        assert_eq!(answered(&host, false).0, "ada");
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn a_new_host_has_an_empty_caller_and_nothing_seen() {
        let host = SharedHost::new();
        assert_eq!(answered(&host, false), (String::new(), None));
        assert_eq!(host.seen(), HostSeen::default());
        assert!(!host.anonymous());
    }

    #[test]
    fn the_default_bearer_and_the_answer_name_the_caller() {
        assert_eq!(default_bearer(&who("ada")), "Bearer bones:ada:acme");
        let credential = credential_from(&credential_answer(&who("ada"), None, None));
        assert_eq!(
            (credential.subject.as_str(), credential.org.as_str()),
            ("ada", "acme")
        );
        assert!(credential.headers.is_empty());
    }

    #[test]
    fn a_refused_connect_error_is_an_ffi_error() {
        let host = SharedHost::default();
        host.source(&SourceMode::Rejects);
        let Err(FfiError::Call { bytes }) = host.credential(false) else {
            panic!("the source did not refuse");
        };
        let wire = bpb::CallError::decode_from_slice(&bytes).expect("a call error");
        assert_eq!(wire.connect_code, "unavailable");
    }

    #[test]
    fn span_ends_set_each_status_and_ignore_what_they_do_not_know() {
        let host = SharedHost::default();
        let mut parents = Vec::new();
        for _ in 0..3 {
            let started = bpb::SpanStarted::decode_from_slice(
                &host.span_start(span_start_bytes("a/B", None)),
            )
            .expect("answers");
            parents.push(started.traceparent);
        }
        ended(&host, &parents[0], bpb::span_end::Status::STATUS_OK);
        ended(&host, &parents[1], bpb::span_end::Status::STATUS_ERROR);
        ended(&host, "00-unknown", bpb::span_end::Status::STATUS_OK);
        host.span_end(vec![0xff, 0xff]);
        let statuses: Vec<_> = host.spans().into_iter().map(|span| span.status).collect();
        assert_eq!(
            statuses,
            [Some("ok".to_owned()), Some("error".to_owned()), None]
        );
        ended(
            &host,
            &parents[2],
            bpb::span_end::Status::STATUS_UNSPECIFIED,
        );
        assert_eq!(host.spans()[2].status.as_deref(), Some("unset"));
    }

    #[test]
    fn a_span_under_a_parent_keeps_the_trace_and_a_bad_start_records_nothing() {
        let host = SharedHost::default();
        let root = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let started = bpb::SpanStarted::decode_from_slice(
            &host.span_start(span_start_bytes("a/B", Some(root))),
        )
        .expect("answers");
        assert!(started.recording);
        let spans = host.spans();
        assert_eq!(spans[0].name, "a/B");
        assert_eq!(spans[0].parent.as_deref(), Some(root));
        assert!(
            started
                .traceparent
                .contains("0af7651916cd43dd8448eb211c80319c")
        );
        assert_ne!(started.traceparent, root);
        let bad = bpb::SpanStarted::decode_from_slice(&host.span_start(vec![0xff, 0xff]))
            .expect("answers");
        assert!(!bad.recording);
        assert_eq!(host.spans().len(), 1);
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The host a foreign wrapper calls: the credential, the unauthenticated
//! refusals and the spans of the env a step built, answered by the Rust side.
//!
//! The foreign wrapper holds a forwarder around [`LaneHost`], so every host
//! call crosses from the wrapper back into Rust, and each is counted under
//! the idiom it exercises.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use api_bones_batch::{Credential, CredentialAsk};
use api_bones_sdk::__private::serde_json::Value as JsonValue;
use api_bones_sdk::call::Notify;
use api_bones_sdk::lane::{self, HostParts, HostSlot};
use api_bones_sdk::{Attributes, SpanEnd, SpanKind, SpanSink, SpanStart, SpanStarted, SpanStatus};
use api_bones_sdk_ffi::{FfiError, FfiHost};
use buffa::Message as _;
use buffa_types::google::protobuf::Timestamp;
use tokio::runtime::Handle;

use crate::census::{self, Subject};
use crate::step;
use crate::wire::boundary as bpb;
use api_bones_sdk::relay;

/// The `FfiHost` of one client the lane opened: the env the step built for it.
pub struct LaneHost {
    name: Arc<OnceLock<&'static str>>,
    parts: HostParts,
    runtime: Option<Handle>,
}

impl LaneHost {
    /// The host of the env behind `parts`; its credential source is read on
    /// `runtime`, never on the thread the foreign side called from.
    #[must_use]
    pub fn new(name: Arc<OnceLock<&'static str>>, parts: HostParts, runtime: Handle) -> Arc<Self> {
        Arc::new(Self {
            name,
            parts,
            runtime: Some(runtime),
        })
    }

    /// A host of an anonymous caller that records nothing: for a test of what
    /// holds hosts.
    #[cfg(test)]
    pub(crate) fn detached(name: Arc<OnceLock<&'static str>>) -> Arc<Self> {
        Arc::new(Self {
            name,
            parts: HostParts::default(),
            runtime: None,
        })
    }

    fn count(&self, idiom: &'static str) {
        let lane = self.name.get().copied().unwrap_or("foreign");
        census::record(&step::current(), lane, Subject::Idiom(idiom)).report();
    }

    /// The credential source's answer, read on the runtime of the harness.
    fn read(&self, ask: CredentialAsk) -> Result<Credential, FfiError> {
        let (source, runtime) = self
            .parts
            .credentials
            .clone()
            .zip(self.runtime.clone())
            .ok_or_else(|| {
                FfiError::from(api_bones_sdk::Error::internal(
                    "the host has no credential source",
                ))
            })?;
        let (answer, wait) = mpsc::channel();
        runtime.spawn(async move {
            let read = source.current(ask).await;
            let _ = answer.send(read);
        });
        wait.recv()
            .map_err(|_| {
                FfiError::from(api_bones_sdk::Error::internal(
                    "the credential read was dropped",
                ))
            })?
            .map_err(|error| FfiError::from(api_bones_sdk::Error::from(error)))
    }

    /// The credential source's answer, and the peers it declares once it has
    /// answered: the order the core reads them in.
    pub(crate) fn credential_with_peers(
        &self,
        refresh: bool,
    ) -> Result<(Vec<u8>, Vec<u8>), FfiError> {
        let answer = self.credential(refresh)?;
        Ok((answer, self.credential_peers()))
    }

    /// The `bones.sdk.v1.CredentialPeers` bytes of what the credential source
    /// declares. A source that names no peers declares no set.
    pub(crate) fn credential_peers(&self) -> Vec<u8> {
        let declared = self
            .parts
            .credentials
            .as_ref()
            .and_then(|source| source.peers());
        bpb::CredentialPeers {
            declared: declared.is_some(),
            spiffe_ids: declared.into_iter().flatten().collect(),
            ..bpb::CredentialPeers::default()
        }
        .encode_to_vec()
    }

    /// What the client presents; `None` when it presents no certificate of its
    /// own.
    pub(crate) fn client_identity(&self) -> Option<Result<lane::ClientIdentityPem, FfiError>> {
        lane::client_identity(&self.parts).map(|stated| stated.map_err(FfiError::from))
    }

    /// The state of the client's cookie jar; `None` when it holds none.
    pub(crate) fn jar_load(&self) -> Option<Vec<u8>> {
        self.parts.cookie_jar.as_ref().map(lane::jar_state)
    }

    /// Holds `state` in the client's cookie jar.
    pub(crate) fn jar_store(&self, state: &[u8]) -> Result<(), FfiError> {
        let held = self
            .parts
            .cookie_jar
            .as_ref()
            .is_some_and(|jar| lane::hold_jar_state(jar, state));
        held.then_some(()).ok_or_else(|| {
            FfiError::from(api_bones_sdk::Error::internal(
                "the host cannot hold the cookie jar state",
            ))
        })
    }
}

/// The host interfaces the calls of a run took, by the id the foreign side
/// asks them under. An ended one stays known, so a late ask is refused rather
/// than taken for an id no call registered.
#[derive(Default)]
pub(crate) struct Interfaces(Mutex<HashMap<u64, Interface>>);

/// What a registered host interface is now.
pub(crate) enum Kept {
    Live(Arc<HostSlot>),
    Ended,
}

struct Interface {
    /// The handle or client whose release ends a retained host.
    owner: Option<u64>,
    slot: Option<Arc<HostSlot>>,
}

impl Interfaces {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Interface>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn register(&self, id: u64, slot: HostSlot) {
        let interface = Interface {
            owner: None,
            slot: Some(Arc::new(slot)),
        };
        self.all().insert(id, interface);
    }

    /// The host under `id`; `None` when no call registered it.
    pub(crate) fn get(&self, id: u64) -> Option<Kept> {
        self.all()
            .get(&id)
            .map(|interface| interface.slot.clone().map_or(Kept::Ended, Kept::Live))
    }

    /// Keeps the host `id` until `owner` is released.
    pub(crate) fn keep(&self, id: u64, owner: u64) {
        if let Some(interface) = self.all().get_mut(&id) {
            interface.owner = Some(owner);
        }
    }

    pub(crate) fn end(&self, id: u64) {
        if let Some(interface) = self.all().get_mut(&id) {
            interface.slot = None;
        }
    }

    /// Ends the hosts kept until `owner` was released.
    pub(crate) fn release(&self, owner: u64) {
        for interface in self.all().values_mut() {
            if interface.owner == Some(owner) {
                interface.slot = None;
            }
        }
    }
}

/// The `bones.sdk.v1.CredentialAnswer` bytes of `credential`.
fn credential_answer(credential: &Credential) -> Vec<u8> {
    bpb::CredentialAnswer {
        answer: Some(bpb::credential_answer::Answer::Credential(Box::new(
            bpb::Credential {
                subject: credential.identity.subject.clone(),
                org: credential.identity.org.clone(),
                headers: credential
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        (name.clone(), String::from_utf8_lossy(value).into_owned())
                    })
                    .collect(),
                ..bpb::Credential::default()
            },
        ))),
        ..bpb::CredentialAnswer::default()
    }
    .encode_to_vec()
}

/// Milliseconds since the Unix epoch of a wire timestamp.
fn millis(timestamp: &Timestamp) -> f64 {
    let whole = Duration::from_secs(timestamp.seconds.unsigned_abs()).as_secs_f64() * 1000.0;
    let whole = if timestamp.seconds < 0 { -whole } else { whole };
    whole + f64::from(timestamp.nanos) / 1_000_000.0
}

/// The attributes of a wire span, as the recorder holds them.
fn attributes<'a>(
    wire: impl IntoIterator<Item = (&'a String, &'a bpb::AttributeValue)>,
) -> Attributes {
    use bpb::attribute_value::Value;
    wire.into_iter()
        .filter_map(|(name, value)| {
            let value = match value.value.as_ref()? {
                Value::String(text) => JsonValue::String(text.clone()),
                Value::Int64(n) => (*n).into(),
                Value::Double(x) => (*x).into(),
                Value::Bool(flag) => (*flag).into(),
            };
            Some((name.clone(), value))
        })
        .collect::<BTreeMap<_, _>>()
}

/// The span the bytes of a `bones.sdk.v1.SpanStart` describe.
fn span_start_of(bytes: &[u8]) -> Option<SpanStart> {
    let wire = bpb::SpanStart::decode_from_slice(bytes).ok()?;
    let kind = match wire.kind.as_known() {
        Some(bpb::span_start::Kind::KIND_CLIENT) => SpanKind::Client,
        _ => SpanKind::Internal,
    };
    Some(SpanStart {
        name: wire.name.clone(),
        start_time_ms: wire.start_time.as_option().map_or(0.0, millis),
        kind,
        parent: wire.parent.clone(),
        tracestate: wire.tracestate.clone(),
        attributes: attributes(wire.attributes.iter()),
    })
}

/// The span end the bytes of a `bones.sdk.v1.SpanEnd` describe.
fn span_end_of(bytes: &[u8]) -> Option<SpanEnd> {
    let wire = bpb::SpanEnd::decode_from_slice(bytes).ok()?;
    let status = match wire.status.as_known() {
        Some(bpb::span_end::Status::STATUS_OK) => SpanStatus::Ok,
        Some(bpb::span_end::Status::STATUS_ERROR) => SpanStatus::Error,
        _ => SpanStatus::Unset,
    };
    Some(SpanEnd {
        traceparent: wire.traceparent.clone(),
        end_time_ms: wire.end_time.as_option().map_or(0.0, millis),
        status,
        error: wire.error.clone(),
        attributes: attributes(wire.attributes.iter()),
    })
}

/// The `bones.sdk.v1.SpanStarted` bytes of `started`.
fn span_started(started: &SpanStarted) -> Vec<u8> {
    bpb::SpanStarted {
        traceparent: started.traceparent.clone(),
        recording: started.recording,
        ..bpb::SpanStarted::default()
    }
    .encode_to_vec()
}

impl FfiHost for LaneHost {
    fn credential(&self, refresh: bool) -> Result<Vec<u8>, FfiError> {
        self.count("host.credential");
        self.read(CredentialAsk { refresh })
            .map(|credential| credential_answer(&credential))
    }

    fn anonymous(&self) -> bool {
        self.count("host.anonymous");
        self.parts.credentials.is_none()
    }

    fn unauthenticated(&self) {
        self.count("host.unauthenticated");
        if let Some(notify) = self.parts.unauthenticated.as_ref() {
            let notify: &Notify = notify;
            notify();
        }
    }

    fn locale(&self) -> Option<String> {
        self.parts.locale.as_ref().and_then(|source| source(()))
    }

    fn span_start(&self, start: Vec<u8>) -> Vec<u8> {
        let start = span_start_of(&start);
        // Events of the core cross as a span of their own: held, never counted
        // or shown to the sink.
        if let Some(start) = start.as_ref().filter(|start| start.name == relay::SPAN) {
            if let Some(events) = start
                .attributes
                .get(relay::ATTRIBUTE)
                .and_then(JsonValue::as_str)
            {
                self.parts.relayed.push(events.to_owned());
            }
            return span_started(&SpanStarted::default());
        }
        self.count("host.span_start");
        let started = self
            .parts
            .sink
            .as_ref()
            .zip(start)
            .map(|(sink, start)| SpanSink::start(sink.as_ref(), &start))
            .unwrap_or_default();
        span_started(&started)
    }

    fn span_end(&self, end: Vec<u8>) {
        self.count("host.span_end");
        if let Some((sink, end)) = self.parts.sink.as_ref().zip(span_end_of(&end)) {
            SpanSink::end(sink.as_ref(), &end);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use api_bones_batch::{CredentialFuture, CredentialSource, Identity};
    use api_bones_sdk::__private::{
        credential_read, decode_call_error, span_end, span_start, span_started,
    };
    use connectrpc::ConnectError;

    use super::*;

    #[derive(Default)]
    struct Recording {
        starts: Mutex<Vec<SpanStart>>,
        ends: Mutex<Vec<SpanEnd>>,
    }

    impl SpanSink for Recording {
        fn start(&self, span: &SpanStart) -> SpanStarted {
            self.starts.lock().expect("lock").push(span.clone());
            SpanStarted {
                traceparent: "00-abc".to_owned(),
                recording: true,
            }
        }

        fn end(&self, end: &SpanEnd) {
            self.ends.lock().expect("lock").push(end.clone());
        }
    }

    #[test]
    fn a_host_names_the_locale_of_its_env() {
        assert!(host_with(HostParts::default(), None).locale().is_none());
        let parts = HostParts {
            locale: Some(Arc::new(|()| Some("fr".to_owned()))),
            ..HostParts::default()
        };
        assert_eq!(host_with(parts, None).locale().as_deref(), Some("fr"));
    }

    fn host_with(parts: HostParts, runtime: Option<Handle>) -> Arc<LaneHost> {
        Arc::new(LaneHost {
            name: Arc::default(),
            parts,
            runtime,
        })
    }

    /// What `parts` answer to a credential read made off the runtime, as the
    /// foreign dispatcher makes it.
    async fn credential_read_on_runtime(parts: HostParts) -> Result<Vec<u8>, FfiError> {
        let host = host_with(parts, Some(Handle::current()));
        tokio::task::spawn_blocking(move || host.credential(false))
            .await
            .expect("joins")
    }

    fn credential() -> Credential {
        Credential {
            identity: Identity {
                subject: "ada".to_owned(),
                org: "acme".to_owned(),
            },
            headers: vec![("authorization".to_owned(), b"Bearer x".to_vec())],
        }
    }

    /// A credential source that always answers.
    fn ready(_: CredentialAsk) -> std::future::Ready<Result<Credential, ConnectError>> {
        std::future::ready(Ok(credential()))
    }

    fn start() -> SpanStart {
        SpanStart {
            name: "acme.v1.Widgets/GetWidget".to_owned(),
            start_time_ms: 1_700_000_000_000.0,
            kind: SpanKind::Client,
            parent: Some("00-parent".to_owned()),
            tracestate: Some("k=v".to_owned()),
            attributes: BTreeMap::from([
                ("s".to_owned(), JsonValue::from("text")),
                ("n".to_owned(), JsonValue::from(7_i64)),
                ("x".to_owned(), JsonValue::from(1.5_f64)),
                ("b".to_owned(), JsonValue::from(true)),
            ]),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_credential_is_read_on_the_runtime_and_crosses_as_a_credential_answer() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let source = move |ask: CredentialAsk| {
            log.lock().expect("lock").push(ask.refresh);
            async move { Ok(credential()) }
        };
        let host = host_with(
            HostParts {
                credentials: Some(Arc::new(source)),
                ..HostParts::default()
            },
            Some(Handle::current()),
        );
        let answer = tokio::task::spawn_blocking(move || host.credential(true))
            .await
            .expect("joins")
            .expect("answers");
        let read = credential_read(&answer).expect("a credential answer");
        assert_eq!(read.identity.subject, "ada");
        assert_eq!(read.identity.org, "acme");
        assert_eq!(
            read.headers,
            vec![("authorization".to_owned(), b"Bearer x".to_vec())]
        );
        assert_eq!(*asked.lock().expect("lock"), [true]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_source_that_cannot_answer_fails_the_credential_with_its_error() {
        let source = |_: CredentialAsk| async { Err(ConnectError::unauthenticated("expired")) };
        let refused = credential_read_on_runtime(HostParts {
            credentials: Some(Arc::new(source)),
            ..HostParts::default()
        })
        .await;
        let Err(FfiError::Call { bytes }) = refused else {
            panic!("answered");
        };
        assert!(decode_call_error(&bytes).is_ok());
    }

    /// A source that names the peers it holds.
    struct Naming(Option<&'static [&'static str]>);

    impl CredentialSource for Naming {
        fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
            Box::pin(async { Ok(credential()) })
        }

        fn peers(&self) -> Option<BTreeSet<String>> {
            self.0
                .map(|ids| ids.iter().map(|&id| id.to_owned()).collect())
        }
    }

    #[test]
    fn the_peers_of_a_credential_cross_as_it_declares_them() {
        const ID: &str = "spiffe://example.test/svc/vault";
        let answered = |credentials: Option<Arc<dyn CredentialSource>>| {
            let parts = HostParts {
                credentials,
                ..HostParts::default()
            };
            let bytes = host_with(parts, None).credential_peers();
            let peers = bpb::CredentialPeers::decode_from_slice(&bytes).expect("peers");
            (peers.declared, peers.spiffe_ids)
        };
        assert_eq!(
            answered(Some(Arc::new(Naming(Some(&[ID]))))),
            (true, vec![ID.to_owned()])
        );
        assert_eq!(
            answered(Some(Arc::new(Naming(Some(&[]))))),
            (true, Vec::new())
        );
        assert_eq!(answered(Some(Arc::new(Naming(None)))), (false, Vec::new()));
        assert_eq!(answered(None), (false, Vec::new()));
    }

    /// A source whose set is replaced while it is held.
    struct Repinned(Arc<Mutex<&'static str>>);

    impl CredentialSource for Repinned {
        fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
            Box::pin(async { Ok(credential()) })
        }

        fn peers(&self) -> Option<BTreeSet<String>> {
            Some(BTreeSet::from([self.0.lock().expect("lock").to_owned()]))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_credential_answer_carries_the_peers_declared_when_it_was_made() {
        const FIRST: &str = "spiffe://example.test/svc/vault";
        const NEXT: &str = "spiffe://example.test/svc/other";
        let pinned = Arc::new(Mutex::new(FIRST));
        let host = host_with(
            HostParts {
                credentials: Some(Arc::new(Repinned(Arc::clone(&pinned)))),
                ..HostParts::default()
            },
            Some(Handle::current()),
        );
        tokio::task::spawn_blocking(move || {
            let carried = || {
                let (_, bytes) = host.credential_with_peers(false).expect("answers");
                bpb::CredentialPeers::decode_from_slice(&bytes)
                    .expect("peers")
                    .spiffe_ids
            };
            assert_eq!(carried(), [FIRST]);
            *pinned.lock().expect("lock") = NEXT;
            assert_eq!(carried(), [NEXT]);
        })
        .await
        .expect("joins");
    }

    struct Held;

    impl lane::HostDispatch for Held {
        fn dispatch<'a>(&'a self, _method: &'a str, _args: &'a [u8]) -> lane::HostReplying<'a> {
            Box::pin(async { Ok(lane::HostReply::Held(true)) })
        }
    }

    #[test]
    fn a_host_interface_is_known_after_it_ended_and_ends_with_its_owner() {
        let interfaces = Interfaces::default();
        assert!(interfaces.get(1).is_none());
        for id in 1..=3 {
            interfaces.register(id, HostSlot::retained(Arc::new(Held)));
        }
        interfaces.keep(1, 40);
        interfaces.keep(2, 41);
        interfaces.release(40);
        assert!(matches!(interfaces.get(1), Some(Kept::Ended)));
        assert!(matches!(interfaces.get(2), Some(Kept::Live(_))));
        interfaces.end(3);
        assert!(matches!(interfaces.get(3), Some(Kept::Ended)));
    }

    #[test]
    fn a_host_without_a_source_or_a_runtime_has_no_credential_and_is_anonymous() {
        let host = LaneHost::detached(Arc::default());
        assert!(host.anonymous());
        let Err(FfiError::Call { bytes }) = host.credential(false) else {
            panic!("answered");
        };
        assert!(decode_call_error(&bytes).is_ok());
    }

    #[test]
    fn a_host_with_a_source_is_not_anonymous() {
        let host = host_with(
            HostParts {
                credentials: Some(Arc::new(ready)),
                ..HostParts::default()
            },
            None,
        );
        assert!(!host.anonymous());
    }

    #[test]
    fn a_read_whose_runtime_is_gone_is_a_refusal_not_a_hang() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let handle = runtime.handle().clone();
        drop(runtime);
        let host = host_with(
            HostParts {
                credentials: Some(Arc::new(ready)),
                ..HostParts::default()
            },
            Some(handle),
        );
        assert!(matches!(host.credential(false), Err(FfiError::Call { .. })));
    }

    #[test]
    fn an_unauthenticated_refusal_tells_the_notify_and_a_host_without_one_ignores_it() {
        let told = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&told);
        let notify: Notify = Arc::new(move || flag.store(true, Ordering::SeqCst));
        let host = host_with(
            HostParts {
                unauthenticated: Some(notify),
                ..HostParts::default()
            },
            None,
        );
        host.unauthenticated();
        assert!(told.load(Ordering::SeqCst));
        LaneHost::detached(Arc::default()).unauthenticated();
    }

    #[test]
    fn a_span_start_reaches_the_sink_and_its_answer_crosses_back() {
        let sink = Arc::new(Recording::default());
        let host = host_with(
            HostParts {
                sink: Some(sink.clone()),
                ..HostParts::default()
            },
            None,
        );
        let started = span_started(&host.span_start(span_start(&start()))).expect("a SpanStarted");
        assert_eq!(
            started,
            SpanStarted {
                traceparent: "00-abc".to_owned(),
                recording: true,
            }
        );
        assert_eq!(*sink.starts.lock().expect("lock"), [start()]);
    }

    /// Counts the events of the thread it is the subscriber of.
    #[derive(Default)]
    struct Events(Arc<AtomicUsize>);

    impl tracing::Subscriber for Events {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn the_span_that_carries_events_is_held_and_neither_counted_nor_shown_to_the_sink() {
        let sink = Arc::new(Recording::default());
        let parts = HostParts {
            sink: Some(sink.clone()),
            ..HostParts::default()
        };
        let relayed = parts.relayed.clone();
        let host = host_with(parts, None);
        let events = r#"[["DEBUG","core",[["name","s","a"]]],["WARN","core",[]]]"#;
        let carrier = SpanStart {
            name: relay::SPAN.to_owned(),
            attributes: BTreeMap::from([(relay::ATTRIBUTE.to_owned(), JsonValue::from(events))]),
            ..start()
        };
        let before = census::global().count();
        let started = span_started(&host.span_start(span_start(&carrier))).expect("a SpanStarted");
        assert_eq!(started, SpanStarted::default());
        assert_eq!(census::global().count(), before);
        assert!(
            sink.starts.lock().expect("lock").is_empty(),
            "no start recorded"
        );
        let seen = Events::default();
        let count = Arc::clone(&seen.0);
        tracing::subscriber::with_default(seen, || relayed.emit());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_span_end_reaches_the_sink_with_its_status_error_and_attributes() {
        let sink = Arc::new(Recording::default());
        let host = host_with(
            HostParts {
                sink: Some(sink.clone()),
                ..HostParts::default()
            },
            None,
        );
        let end = SpanEnd {
            traceparent: "00-abc".to_owned(),
            end_time_ms: 1_700_000_001_000.0,
            status: SpanStatus::Error,
            error: Some("not_found widget".to_owned()),
            attributes: BTreeMap::from([("n".to_owned(), JsonValue::from(2_i64))]),
        };
        host.span_end(span_end(&end));
        assert_eq!(*sink.ends.lock().expect("lock"), [end]);
    }

    #[test]
    fn a_host_without_a_sink_or_given_unreadable_bytes_records_nothing() {
        let detached = LaneHost::detached(Arc::default());
        let started = span_started(&detached.span_start(span_start(&start()))).expect("answers");
        assert_eq!(started, SpanStarted::default());
        detached.span_end(span_end(&SpanEnd {
            traceparent: String::new(),
            end_time_ms: 0.0,
            status: SpanStatus::Unset,
            error: None,
            attributes: BTreeMap::new(),
        }));

        let sink = Arc::new(Recording::default());
        let host = host_with(
            HostParts {
                sink: Some(sink.clone()),
                ..HostParts::default()
            },
            None,
        );
        let started = span_started(&host.span_start(vec![0xff, 0xff])).expect("answers");
        assert_eq!(started, SpanStarted::default());
        host.span_end(vec![0xff, 0xff]);
        assert!(
            sink.starts.lock().expect("lock").is_empty(),
            "no start recorded"
        );
        assert!(sink.ends.lock().expect("lock").is_empty());
    }

    #[test]
    fn a_wire_timestamp_reads_as_the_milliseconds_since_the_epoch_on_either_side_of_it() {
        let at = |seconds, nanos| Timestamp {
            seconds,
            nanos,
            ..Timestamp::default()
        };
        assert!((millis(&at(1_700_000_000, 500_000_000)) - 1_700_000_000_500.0).abs() < 1e-6);
        assert!(millis(&at(0, 0)).abs() < f64::EPSILON);
        assert!((millis(&at(-2, 250_000_000)) + 1_750.0).abs() < 1e-6);
    }

    #[test]
    fn unspecified_kinds_and_statuses_read_as_internal_and_unset_and_an_empty_value_is_dropped() {
        let wire = bpb::SpanStart {
            attributes: [("none".to_owned(), bpb::AttributeValue::default())]
                .into_iter()
                .collect(),
            ..bpb::SpanStart::default()
        }
        .encode_to_vec();
        let read = span_start_of(&wire).expect("reads");
        assert_eq!(read.kind, SpanKind::Internal);
        assert!(read.start_time_ms.abs() < f64::EPSILON);
        assert!(read.attributes.is_empty());
        let wire = bpb::SpanEnd::default().encode_to_vec();
        let read = span_end_of(&wire).expect("reads");
        assert_eq!(read.status, SpanStatus::Unset);
        assert!(read.end_time_ms.abs() < f64::EPSILON);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_built_for_a_client_reads_its_source_on_the_given_runtime() {
        let host = LaneHost::new(
            Arc::default(),
            HostParts {
                credentials: Some(Arc::new(ready)),
                ..HostParts::default()
            },
            Handle::current(),
        );
        assert!(!host.anonymous());
        let answer = tokio::task::spawn_blocking(move || host.credential(false))
            .await
            .expect("joins")
            .expect("answers");
        assert_eq!(
            credential_read(&answer)
                .expect("a credential answer")
                .identity
                .subject,
            "ada"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_source_that_dies_mid_read_is_a_refusal_not_a_hang() {
        let source = |_: CredentialAsk| async {
            let alive = std::hint::black_box(false);
            assert!(alive, "the source died");
            Ok(credential())
        };
        let refused = credential_read_on_runtime(HostParts {
            credentials: Some(Arc::new(source)),
            ..HostParts::default()
        })
        .await;
        assert!(matches!(refused, Err(FfiError::Call { .. })));
    }

    #[test]
    fn every_host_call_is_counted_under_its_idiom() {
        let before = census::global().count();
        let host = LaneHost::detached(Arc::default());
        let _ = host.anonymous();
        host.unauthenticated();
        let _ = host.credential(false);
        let _ = host.span_start(Vec::new());
        host.span_end(Vec::new());
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 5);
        assert_eq!(after.reported - before.reported, 5);
    }
}

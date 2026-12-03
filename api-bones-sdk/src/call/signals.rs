// SPDX-License-Identifier: MIT
//! The end of a session, applied once by every SDK instance of a service
//! origin.
//!
//! The ended thing is the cookie session, and a browser holds one per origin,
//! so the origin has one `uint64` epoch: kept in the host's durable store
//! under `brefwiz.api-bones/v1/<service origin>/session-epoch`, and broadcast
//! as a `bones.sdk.v1.HostSignal` on the channel
//! `brefwiz.api-bones/v1/<service origin>`. An instance applies a received
//! epoch only when it is greater than the last one it applied, and tells its
//! host of an end once until a call sent with credentials succeeds again. No
//! Layer 2 surface reaches the epoch through [`super::CallEnv::store`].
//!
//! The channel and the store are writable by every script of the origin, so an
//! epoch read from them is untrusted: it counts only within `1..=EPOCH_MAX`,
//! and no value of it suppresses what an instance does on its own end.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use api_bones_rt::{MaybeSend, MaybeSync};

use super::Notify;
use super::store::{HostStore, KEY_PREFIX};
use crate::boundary::{session_ended_bytes, session_ended_read};

/// The greatest epoch an end can carry, exact in JavaScript too.
const EPOCH_MAX: u64 = (1 << 53) - 1;

/// `epoch` when it lies in `1..=EPOCH_MAX`.
fn valid(epoch: u64) -> Option<u64> {
    (1..=EPOCH_MAX).contains(&epoch).then_some(epoch)
}

/// The name of the channel the instances of `origin` signal each other on.
pub(crate) fn channel_name(origin: &str) -> String {
    format!("{KEY_PREFIX}/{origin}")
}

/// What a host gives an env to learn of, and to tell, the end of its session.
pub(crate) trait SignalHost: MaybeSend + MaybeSync {
    /// The signals of the instance over this host for the service `origin`, of
    /// an env bound to the server `base` which releases what it holds for the
    /// session with `release`.
    fn join(&self, base: &http::Uri, origin: &str, release: Notify) -> Arc<SessionSignals>;
}

/// The open channel and resume subscription of one instance; dropping it
/// closes both.
pub(crate) trait SignalLink: MaybeSend + MaybeSync {
    /// Broadcasts `message` to the other instances of the origin. A host
    /// without a channel drops it.
    fn post(&self, message: &[u8]);
}

/// The end-of-session state of one SDK instance for one service origin.
pub(crate) struct SessionSignals {
    /// The last epoch this instance applied.
    applied: AtomicU64,
    /// Whether the host was told of the current end; reset when the session
    /// proves live again.
    told: AtomicBool,
    /// The host's durable store and the key of the origin's epoch in it.
    durable: Option<(Arc<dyn HostStore>, String)>,
    link: OnceLock<Box<dyn SignalLink>>,
    /// What the envs of the instance release when the session ends.
    releases: Mutex<Vec<Notify>>,
    /// Tells the host the session ended.
    tell: Notify,
}

impl SessionSignals {
    /// The signals of a new instance. Its baseline is the stored epoch (0
    /// without a durable store), so it never applies an end that is past.
    pub(crate) fn new(origin: &str, durable: Option<Arc<dyn HostStore>>, tell: Notify) -> Self {
        let signals = Self {
            applied: AtomicU64::new(0),
            told: AtomicBool::new(false),
            durable: durable
                .map(|store| (store, format!("{}/session-epoch", channel_name(origin)))),
            link: OnceLock::new(),
            releases: Mutex::new(Vec::new()),
            tell,
        };
        signals.applied.store(signals.stored(), Ordering::SeqCst);
        signals
    }

    /// Posts the ends this instance sees through `link`, which the instance
    /// keeps open as long as it lives. A second link is dropped.
    pub(crate) fn link(&self, link: Box<dyn SignalLink>) {
        drop(self.link.set(link));
    }

    /// Runs `release` on every end the instance applies from now on.
    pub(crate) fn holds(&self, release: Notify) {
        self.releases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(release);
    }

    /// This instance saw the session end: a server refused the caller and a
    /// renewed credential did not cure it. Every env releases what it held for
    /// the session, whatever any epoch says; the first sight of the end is
    /// also published to the other instances and told to the host.
    pub(crate) fn ended_here(&self) {
        self.end(|| self.publish());
    }

    /// A call sent with credentials succeeded: the session is live, so its
    /// next end is told.
    pub(crate) fn live(&self) {
        self.told.store(false, Ordering::SeqCst);
    }

    /// A message of the origin's channel. One that names no valid end is
    /// ignored.
    pub(crate) fn received(&self, message: &[u8]) {
        if let Some(epoch) = session_ended_read(message).and_then(valid) {
            self.apply(epoch);
        }
    }

    /// The host resumed: an end it missed while it was not running is applied.
    pub(crate) fn resumed(&self) {
        self.apply(self.stored());
    }

    /// The stored epoch; 0 when there is no store, no entry, or the entry is
    /// not a plain decimal in `1..=EPOCH_MAX`.
    fn stored(&self) -> u64 {
        self.durable
            .as_ref()
            .and_then(|(store, key)| store.get(key).ok().flatten())
            .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse().ok())
            .and_then(valid)
            .unwrap_or(0)
    }

    /// Applies an end another instance published, when `epoch` is newer than
    /// the last one applied.
    fn apply(&self, epoch: u64) {
        if self.applied.fetch_max(epoch, Ordering::SeqCst) < epoch {
            self.end(|| ());
        }
    }

    /// Ends the session: every env releases what it held for it and, unless
    /// the host was already told of this end, `publish` runs and the host is
    /// told.
    fn end(&self, publish: impl FnOnce()) {
        let releases = self
            .releases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for release in releases {
            release();
        }
        if !self.told.swap(true, Ordering::SeqCst) {
            publish();
            (self.tell)();
        }
    }

    /// Lets the other instances know of an end seen here. When one of them
    /// already stored it, its epoch is taken over; otherwise a new one is
    /// minted, stored and broadcast, unless none is left below `EPOCH_MAX`.
    fn publish(&self) {
        let stored = self.stored();
        let applied = self.applied.load(Ordering::SeqCst);
        if stored > applied {
            self.applied.fetch_max(stored, Ordering::SeqCst);
            return;
        }
        let Some(minted) = stored.max(applied).checked_add(1).and_then(valid) else {
            return;
        };
        self.applied.fetch_max(minted, Ordering::SeqCst);
        if let Some((store, key)) = &self.durable {
            // A store that refuses the write leaves the broadcast to carry
            // the end.
            let _refused = store.put(key, &minted.to_string());
        }
        if let Some(link) = self.link.get() {
            link.post(&session_ended_bytes(minted));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use api_bones::connect::Idempotency;
    use api_bones_batch::Anonymous;
    use api_bones_page::RevisionCache;
    use connectrpc::ConnectError;

    use super::*;
    use crate::call::store::memory::Memory;
    use crate::call::{CallEnv, StoreScope};
    use crate::span::{SpanEnd, SpanSink, SpanStart, SpanStarted};

    const ORIGIN: &str = "https://a.example";
    const KEY: &str = "brefwiz.api-bones/v1/https://a.example/session-epoch";

    impl Memory {
        fn holding(value: &str) -> Arc<Self> {
            let memory = Arc::new(Self::default());
            memory.put(KEY, value).unwrap();
            memory
        }

        fn value(&self) -> Option<String> {
            self.entries.lock().unwrap().get(KEY).cloned()
        }
    }

    /// A channel that keeps what was posted on it.
    #[derive(Clone, Default)]
    struct Posted(Arc<Mutex<Vec<Vec<u8>>>>);

    impl Posted {
        fn epochs(&self) -> Vec<u64> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter_map(|message| session_ended_read(message))
                .collect()
        }
    }

    impl SignalLink for Posted {
        fn post(&self, message: &[u8]) {
            self.0.lock().unwrap().push(message.to_vec());
        }
    }

    fn counter() -> (Notify, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&count);
        (
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
            count,
        )
    }

    struct Instance {
        signals: SessionSignals,
        told: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
        posted: Posted,
    }

    impl Instance {
        fn over(durable: Option<Arc<Memory>>) -> Self {
            let (tell, told) = counter();
            let (release, released) = counter();
            let posted = Posted::default();
            let signals = SessionSignals::new(
                ORIGIN,
                durable.map(|store| store as Arc<dyn HostStore>),
                tell,
            );
            signals.link(Box::new(posted.clone()));
            signals.holds(release);
            Self {
                signals,
                told,
                released,
                posted,
            }
        }

        fn told(&self) -> usize {
            self.told.load(Ordering::SeqCst)
        }

        fn released(&self) -> usize {
            self.released.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn the_channel_is_named_by_the_service_origin() {
        assert_eq!(
            channel_name(ORIGIN),
            "brefwiz.api-bones/v1/https://a.example"
        );
    }

    #[test]
    fn an_end_seen_here_is_applied_stored_and_broadcast() {
        let store = Arc::new(Memory::default());
        let tab = Instance::over(Some(Arc::clone(&store)));
        tab.signals.ended_here();
        assert_eq!(tab.told(), 1);
        assert_eq!(tab.released.load(Ordering::SeqCst), 1);
        assert_eq!(store.value().as_deref(), Some("1"));
        assert_eq!(tab.posted.epochs(), [1]);
    }

    #[test]
    fn the_same_end_by_signal_and_by_catch_up_applies_once() {
        let store = Arc::new(Memory::default());
        let a = Instance::over(Some(Arc::clone(&store)));
        let b = Instance::over(Some(store));
        a.signals.ended_here();
        let message = a.posted.0.lock().unwrap()[0].clone();
        b.signals.received(&message);
        b.signals.resumed();
        b.signals.received(&message);
        assert_eq!(b.told(), 1);
        assert_eq!(b.released.load(Ordering::SeqCst), 1);
        assert_eq!(b.posted.epochs(), [] as [u64; 0]);
    }

    #[test]
    fn a_frozen_instance_learns_the_end_once_on_resuming() {
        let store = Arc::new(Memory::default());
        let a = Instance::over(Some(Arc::clone(&store)));
        let b = Instance::over(Some(store));
        a.signals.ended_here();
        b.signals.resumed();
        b.signals.resumed();
        assert_eq!(b.told(), 1);
    }

    #[test]
    fn an_end_another_instance_already_minted_is_applied_and_not_broadcast() {
        let store = Arc::new(Memory::default());
        let a = Instance::over(Some(Arc::clone(&store)));
        let b = Instance::over(Some(Arc::clone(&store)));
        a.signals.ended_here();
        b.signals.ended_here();
        assert_eq!(b.told(), 1);
        assert_eq!(b.posted.epochs(), [] as [u64; 0]);
        assert_eq!(store.value().as_deref(), Some("1"));
    }

    #[test]
    fn a_new_instance_never_applies_a_past_end() {
        let store = Memory::holding("7");
        let tab = Instance::over(Some(Arc::clone(&store)));
        tab.signals.resumed();
        tab.signals.received(&session_ended_bytes(7));
        assert_eq!(tab.told(), 0);
        tab.signals.ended_here();
        assert_eq!(store.value().as_deref(), Some("8"));
        assert_eq!(tab.posted.epochs(), [8]);
    }

    #[test]
    fn a_cleared_store_still_gets_an_epoch_newer_for_every_instance() {
        let store = Memory::holding("4");
        let tab = Instance::over(Some(Arc::clone(&store)));
        store.remove(KEY).unwrap();
        tab.signals.ended_here();
        assert_eq!(tab.posted.epochs(), [5]);
    }

    #[test]
    fn an_unparsable_or_unreadable_epoch_reads_as_zero() {
        let failing = Arc::new(Memory::failing());
        for store in [Memory::holding("soon"), Memory::holding("-1"), failing] {
            let tab = Instance::over(Some(store));
            tab.signals.ended_here();
            assert_eq!(tab.posted.epochs(), [1]);
            assert_eq!(tab.told(), 1);
        }
    }

    #[test]
    fn without_a_durable_store_the_counter_lives_in_the_instance() {
        let tab = Instance::over(None);
        tab.signals.resumed();
        assert_eq!(tab.told(), 0);
        tab.signals.ended_here();
        tab.signals.live();
        tab.signals.ended_here();
        assert_eq!(tab.posted.epochs(), [1, 2]);
        assert_eq!(tab.told(), 2);
    }

    #[test]
    fn a_message_that_names_no_end_is_ignored() {
        let tab = Instance::over(None);
        tab.signals.received(&[]);
        tab.signals.received(&[0xff, 0xff]);
        assert_eq!(tab.told(), 0);
    }

    #[test]
    fn a_bad_epoch_is_dropped_or_reads_as_zero_and_the_own_end_is_unaffected() {
        let past_the_maximum = (EPOCH_MAX + 1).to_string();
        let huge = u64::MAX.to_string();
        for bad in [huge.as_str(), &past_the_maximum, "0", "soon", "+7", ""] {
            let store = Memory::holding(bad);
            let tab = Instance::over(Some(Arc::clone(&store)));
            tab.signals.resumed();
            for epoch in [u64::MAX, EPOCH_MAX + 1, 0] {
                tab.signals.received(&session_ended_bytes(epoch));
            }
            assert_eq!((tab.told(), tab.released()), (0, 0), "{bad}");
            tab.signals.ended_here();
            assert_eq!((tab.told(), tab.released()), (1, 1), "{bad}");
            assert_eq!(tab.posted.epochs(), [1], "{bad}");
            assert_eq!(store.value().as_deref(), Some("1"), "{bad}");
        }
    }

    #[test]
    fn an_own_end_at_the_last_epoch_is_told_once_and_published_nowhere() {
        let last = EPOCH_MAX.to_string();
        let store = Memory::holding(&last);
        let tab = Instance::over(Some(Arc::clone(&store)));
        tab.signals.ended_here();
        tab.signals.ended_here();
        assert_eq!((tab.told(), tab.released()), (1, 2));
        assert_eq!(tab.posted.epochs(), [] as [u64; 0]);
        assert_eq!(store.value(), Some(last));
    }

    #[test]
    fn a_signalled_end_then_seen_here_releases_again_and_is_told_once() {
        let tab = Instance::over(None);
        tab.signals.received(&session_ended_bytes(1));
        tab.signals.ended_here();
        assert_eq!((tab.told(), tab.released()), (1, 2));
        assert_eq!(tab.posted.epochs(), [] as [u64; 0]);
    }

    #[test]
    fn an_end_after_the_session_was_live_again_is_told_again() {
        let tab = Instance::over(Some(Arc::new(Memory::default())));
        tab.signals.ended_here();
        tab.signals.live();
        tab.signals.ended_here();
        assert_eq!(tab.told(), 2);
        assert_eq!(tab.posted.epochs(), [1, 2]);
    }

    #[test]
    fn an_epoch_far_ahead_applies_and_is_told_once() {
        let tab = Instance::over(None);
        tab.signals.received(&session_ended_bytes(1000));
        tab.signals.received(&session_ended_bytes(1000));
        assert_eq!((tab.told(), tab.released()), (1, 1));
    }

    #[test]
    fn two_instances_minting_the_same_epoch_are_each_told_once() {
        let a = Instance::over(None);
        let b = Instance::over(None);
        a.signals.ended_here();
        b.signals.ended_here();
        assert_eq!(a.posted.epochs(), b.posted.epochs());
        a.signals
            .received(&session_ended_bytes(b.posted.epochs()[0]));
        b.signals
            .received(&session_ended_bytes(a.posted.epochs()[0]));
        assert_eq!((a.told(), b.told()), (1, 1));
    }

    #[test]
    fn a_second_link_is_dropped_and_an_instance_without_one_still_applies() {
        let tab = Instance::over(None);
        let second = Posted::default();
        tab.signals.link(Box::new(second.clone()));
        tab.signals.ended_here();
        assert_eq!(second.epochs(), [] as [u64; 0]);
        let (tell, told) = counter();
        SessionSignals::new(ORIGIN, None, tell).ended_here();
        assert_eq!(told.load(Ordering::SeqCst), 1);
    }

    struct Quiet;

    impl SpanSink for Quiet {
        fn start(&self, _: &SpanStart) -> SpanStarted {
            SpanStarted::default()
        }

        fn end(&self, _: &SpanEnd) {}
    }

    /// A host with no channel that hands out the signals it made.
    struct Host {
        tell: Notify,
        durable: Arc<Memory>,
        joined: Mutex<Vec<(String, Arc<SessionSignals>)>>,
    }

    impl SignalHost for Arc<Host> {
        fn join(&self, base: &http::Uri, origin: &str, release: Notify) -> Arc<SessionSignals> {
            let signals = Arc::new(SessionSignals::new(
                origin,
                Some(Arc::clone(&self.durable) as Arc<dyn HostStore>),
                Arc::clone(&self.tell),
            ));
            signals.holds(release);
            self.joined
                .lock()
                .unwrap()
                .push((base.to_string(), Arc::clone(&signals)));
            signals
        }
    }

    #[test]
    fn a_bound_env_ends_its_session_through_the_signals_of_its_origin() {
        let (tell, told) = counter();
        let (direct, directly) = counter();
        let host = Arc::new(Host {
            tell,
            durable: Arc::new(Memory::default()),
            joined: Mutex::default(),
        });
        let env = CallEnv::hosted(
            Some(Anonymous),
            Arc::new(Quiet),
            RevisionCache::default(),
            direct,
        )
        .with_signals(Arc::new(Arc::clone(&host)))
        .with_store(
            StoreScope::Durable,
            Arc::clone(&host.durable) as Arc<dyn HostStore>,
        );
        assert!(host.joined.lock().unwrap().is_empty());

        let (_, bound) = env.at("https://a.example/api").unwrap();
        let (base, signals) = host.joined.lock().unwrap()[0].clone();
        assert_eq!(base, "https://a.example/api");

        bound.refused(&ConnectError::unauthenticated("revoked"), None, true);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        assert_eq!(directly.load(Ordering::SeqCst), 0);
        assert_eq!(host.durable.value().as_deref(), Some("1"));
        signals.resumed();
        assert_eq!(told.load(Ordering::SeqCst), 1);

        let surface = bound.with_surface("widgets");
        let store = surface.store(StoreScope::Durable).unwrap();
        assert_eq!(store.get("session-epoch").unwrap(), None);

        env.refused(&ConnectError::unauthenticated("unbound"), None, true);
        assert_eq!(directly.load(Ordering::SeqCst), 1);
    }

    async fn answered(env: &CallEnv) {
        env.call("acme.v1.Widgets", "GetWidget")
            .unary(Idempotency::NoSideEffects, |_| async { Ok(()) })
            .await
            .expect("answered");
    }

    async fn streamed(env: &CallEnv, frames: Vec<Result<u32, ConnectError>>) {
        let mut frames = Some(frames);
        let stream = env
            .call("acme.v1.Widgets", "WatchWidgets")
            .stream(Idempotency::NoSideEffects, move |_| {
                let frames = frames.take().expect("one open");
                async move { Ok(futures_util::stream::iter(frames)) }
            })
            .await
            .expect("opened");
        while let Ok(Some(_)) = stream.next().await {}
    }

    #[tokio::test]
    async fn only_a_success_sent_with_credentials_proves_the_session_live() {
        let (tell, told) = counter();
        let host = Arc::new(Host {
            tell,
            durable: Arc::new(Memory::default()),
            joined: Mutex::default(),
        });
        let env = CallEnv::anonymous().with_signals(Arc::new(Arc::clone(&host)));
        let (_, session) = env.at("https://a.example/api").unwrap();
        let (_, public) = env.at("https://a.example/public").unwrap();
        let end = |env: &CallEnv| {
            env.refused(&ConnectError::unauthenticated("revoked"), None, true);
            told.load(Ordering::SeqCst)
        };
        assert_eq!(end(&session), 1);
        answered(&session).await;
        assert_eq!(end(&session), 2);

        streamed(&session, vec![Ok(1)]).await;
        assert_eq!(end(&session), 3);

        streamed(&session, Vec::new()).await;
        assert_eq!(end(&session), 4);

        streamed(&session, vec![Err(ConnectError::unavailable("down"))]).await;
        assert_eq!(end(&session), 4);

        assert_eq!(end(&public), 5);
        answered(&public).await;
        streamed(&public, vec![Ok(1)]).await;
        assert_eq!(end(&public), 5);
    }
}

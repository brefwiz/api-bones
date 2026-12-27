// SPDX-License-Identifier: MIT
//! Concurrent identical reads, answered by one request.
//!
//! A call of a method the generated descriptor declares as a unary read, whose
//! caller can be named, joins the flight of the calls that ask the same thing
//! as the same caller; the first caller launches it, and every caller reads
//! its own copy of what it settles with. The flight owns the request: it is
//! cancelled when the last caller leaves, and no caller's leaving cancels it
//! before. The table keeps a flight only while it is in flight; there is no
//! cache behind it and nothing to configure.
//!
//! A read on the wire may have been answered before a change, so it is not
//! joined once the reads are retired: by [`retire_reads`], or by a write of
//! this process finishing. Callers already waiting keep their answer.
//!
//! A call is shared only with calls of the same server: the origin the env is
//! bound to is part of what two calls must agree on, and an env bound to none
//! shares nothing. An env derived with another credential source, trust, client
//! identity or cookie jar keeps its own table.
//!
//! A caller is named by what it sends: the subject and organization of its
//! credential and a digest of the credential's headers, or, on a browser that
//! calls as the session of the page, a digest of the page's CSRF
//! synchronizer. Credential and synchronizer values enter the key as SHA-256
//! digests only and are never shown by `Debug`. A caller that cannot be named
//! (the credential cannot be read, or says no subject and no synchronizer is
//! held) shares with no one.
//!
//! The client stamp a call carries is not in the key: the table belongs to one
//! env, and the stamp is assigned to an env when its host builds it.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};
use std::time::Duration;

use api_bones::connect::{Idempotency, retries_for};
use api_bones_batch::{Credential, CredentialSource, digest, header_hash};
use api_bones_rt::{self as rt, MaybeSend, Task};
use connectrpc::ConnectError;

use super::attempt::LatestAttempt;
use super::identity::WalkGuard;
use super::run::{self, Plan};
use super::{CALL_BUDGET, Call, CallEnv, child_ctx, refusal};
use crate::baggage::{self, Baggage};
use crate::error::{CANCELED, Error};
use crate::span::SpanStatus;

/// The value of the `idempotency_level` option of `NO_SIDE_EFFECTS`.
const NO_SIDE_EFFECTS: i32 = 1;

/// The `service/method` names each decoded descriptor declares as reads.
type Decoded = BTreeMap<(usize, usize), Arc<BTreeSet<String>>>;

/// Whether `descriptor`, a serialized file descriptor set, declares
/// `service`'s `method` as a unary read.
///
/// A descriptor is decoded once for the life of the process; one that does not
/// decode declares nothing, so no call through it is shared.
pub(super) fn declared_read(descriptor: &'static [u8], service: &str, method: &str) -> bool {
    static DECODED: Mutex<Decoded> = Mutex::new(BTreeMap::new());
    let reads = {
        let mut decoded = DECODED.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            decoded
                .entry((descriptor.as_ptr() as usize, descriptor.len()))
                .or_insert_with(|| Arc::new(reads_of(descriptor))),
        )
    };
    reads.contains(&format!("{service}/{method}"))
}

/// The `service/method` names `descriptor` declares as unary reads.
///
/// Reads the protobuf wire format of a `FileDescriptorSet` directly, so the
/// browser build carries no descriptor library. A malformed descriptor
/// declares nothing.
fn reads_of(descriptor: &[u8]) -> BTreeSet<String> {
    let mut reads = BTreeSet::new();
    if collect_files(descriptor, &mut reads).is_none() {
        reads.clear();
    }
    reads
}

/// A field of a message: its number and its value.
enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// A fixed-width value, which no field read here uses.
    Fixed,
}

/// Reads a varint from the front of `buf`, returning it and what follows.
fn varint(buf: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0u64;
    for (index, byte) in buf.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7f).checked_shl(u32::try_from(index * 7).ok()?)?;
        if byte & 0x80 == 0 {
            return Some((value, buf.get(index + 1..)?));
        }
    }
    None
}

/// Reads the next field of `buf`, skipping nothing: its number, value and
/// what follows. `None` when `buf` is malformed.
fn field(buf: &[u8]) -> Option<(u64, Value<'_>, &[u8])> {
    let (tag, rest) = varint(buf)?;
    match tag & 7 {
        0 => {
            let (value, rest) = varint(rest)?;
            Some((tag >> 3, Value::Varint(value), rest))
        }
        1 => Some((tag >> 3, Value::Fixed, rest.get(8..)?)),
        2 => {
            let (len, rest) = varint(rest)?;
            let len = usize::try_from(len).ok()?;
            Some((tag >> 3, Value::Bytes(rest.get(..len)?), rest.get(len..)?))
        }
        5 => Some((tag >> 3, Value::Fixed, rest.get(4..)?)),
        _ => None,
    }
}

/// Calls `visit` with every field of `buf`; `None` when `buf` is malformed.
fn fields<'a>(mut buf: &'a [u8], mut visit: impl FnMut(u64, Value<'a>)) -> Option<()> {
    while !buf.is_empty() {
        let (number, value, rest) = field(buf)?;
        visit(number, value);
        buf = rest;
    }
    Some(())
}

/// Adds the reads of every file of the `FileDescriptorSet` `set`.
fn collect_files(set: &[u8], reads: &mut BTreeSet<String>) -> Option<()> {
    let mut files = Vec::new();
    fields(set, |number, value| {
        if let (1, Value::Bytes(file)) = (number, value) {
            files.push(file);
        }
    })?;
    files
        .into_iter()
        .try_for_each(|file| collect_services(file, reads))
}

/// Adds the reads of every service of the `FileDescriptorProto` `file`.
fn collect_services(file: &[u8], reads: &mut BTreeSet<String>) -> Option<()> {
    let mut package = &[][..];
    let mut services = Vec::new();
    fields(file, |number, value| match (number, value) {
        (2, Value::Bytes(name)) => package = name,
        (6, Value::Bytes(service)) => services.push(service),
        _ => {}
    })?;
    let package = std::str::from_utf8(package).ok()?;
    services
        .into_iter()
        .try_for_each(|service| collect_methods(package, service, reads))
}

/// Adds the reads of the `ServiceDescriptorProto` `service` of `package`.
fn collect_methods(package: &str, service: &[u8], reads: &mut BTreeSet<String>) -> Option<()> {
    let mut name = &[][..];
    let mut methods = Vec::new();
    fields(service, |number, value| match (number, value) {
        (1, Value::Bytes(bytes)) => name = bytes,
        (2, Value::Bytes(method)) => methods.push(method),
        _ => {}
    })?;
    let name = std::str::from_utf8(name).ok()?;
    let service = if package.is_empty() {
        name.to_owned()
    } else {
        format!("{package}.{name}")
    };
    for method in methods {
        match read_method(method) {
            Parsed::Malformed => return None,
            Parsed::Skip => {}
            Parsed::Read(method) => {
                reads.insert(format!("{service}/{method}"));
            }
        }
    }
    Some(())
}

/// What a `MethodDescriptorProto` is to the set of reads.
enum Parsed {
    /// The method is malformed.
    Malformed,
    /// The method is not a unary read.
    Skip,
    /// The method is a unary read of this name.
    Read(String),
}

/// The name of the `MethodDescriptorProto` `method` when it is a unary read.
fn read_method(method: &[u8]) -> Parsed {
    parse_method(method).unwrap_or(Parsed::Malformed)
}

/// `read_method`, with `None` for a malformed `method`.
fn parse_method(method: &[u8]) -> Option<Parsed> {
    let mut name = &[][..];
    let mut options = &[][..];
    let mut streams = false;
    fields(method, |number, value| match (number, value) {
        (1, Value::Bytes(bytes)) => name = bytes,
        (4, Value::Bytes(bytes)) => options = bytes,
        (5 | 6, Value::Varint(flag)) => streams |= flag != 0,
        _ => {}
    })?;
    let mut level = 0;
    fields(options, |number, value| {
        if let (34, Value::Varint(value)) = (number, value) {
            level = value;
        }
    })?;
    let name = std::str::from_utf8(name).ok()?;
    let is_read = !streams && level == u64::try_from(NO_SIDE_EFFECTS).ok()?;
    Some(if is_read {
        Parsed::Read(name.to_owned())
    } else {
        Parsed::Skip
    })
}

/// Who a shared call is made as: what two calls must agree on to be answered
/// by one request.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Who {
    /// The subject and organization of the credential, and a digest of its
    /// headers.
    Credential {
        subject: String,
        org: String,
        headers: [u8; 32],
    },
    /// The browser session of a page, named by a digest of the CSRF
    /// synchronizer the page holds for it.
    Session { synchronizer: [u8; 32] },
}

impl Who {
    /// Names the caller `credential` speaks for. A credential that says both
    /// a subject and an organization is its own lane; one that says neither
    /// is a browser's, named by the synchronizer `browser` reads, provided it
    /// also carries no header of its own: a credential that proves itself by
    /// a header or names only one of the two is never taken for the page's
    /// session. `None` when the caller cannot be named: the credential could
    /// not be read, it says nobody, or the synchronizer is missing.
    pub(super) fn of(
        credential: Option<&Credential>,
        browser: impl FnOnce() -> Option<String>,
    ) -> Option<Self> {
        let credential = credential?;
        let identity = &credential.identity;
        if !identity.subject.is_empty() && !identity.org.is_empty() {
            return Some(Self::Credential {
                subject: identity.subject.clone(),
                org: identity.org.clone(),
                headers: header_hash(&credential.headers),
            });
        }
        if !(identity.subject.is_empty()
            && identity.org.is_empty()
            && credential.headers.is_empty())
        {
            return None;
        }
        let synchronizer = browser()?;
        Some(Self::Session {
            synchronizer: digest(synchronizer.as_bytes()),
        })
    }
}

/// Shows who, never what proves it: the subject and organization of a
/// credential, no digest.
impl fmt::Debug for Who {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credential { subject, org, .. } => f
                .debug_struct("Credential")
                .field("subject", subject)
                .field("org", org)
                .finish_non_exhaustive(),
            Self::Session { .. } => f.debug_struct("Session").finish_non_exhaustive(),
        }
    }
}

/// The browser session `env` calls as, and the synchronizer its page holds.
#[cfg(target_arch = "wasm32")]
fn browser_session(env: &CallEnv) -> Option<String> {
    if env.states_trust() || env.jar.is_some() {
        return None;
    }
    let origin = env
        .origin
        .as_deref()
        .and_then(|origin| origin.parse::<http::Uri>().ok())?;
    if !api_bones_transport::takes_session_path(&origin) {
        return None;
    }
    api_bones_transport::session_csrf(&origin)
}

/// A native process has no browser session.
#[cfg(not(target_arch = "wasm32"))]
fn browser_session(_env: &CallEnv) -> Option<String> {
    None
}

/// Who makes a shared call, to which server, and the credential it read to
/// say so.
pub(super) struct Caller {
    who: Who,
    origin: Arc<str>,
    /// What the first send of the flight carries: the caller reads its
    /// credential in its own task, where the flight does not run.
    seed: Credential,
}

impl Caller {
    /// The caller of a call made through `env` as `credential`; `None` when
    /// the env is bound to no server or the caller cannot be named.
    pub(super) fn of(env: &CallEnv, credential: Option<Credential>) -> Option<Self> {
        let origin = Arc::clone(env.origin.as_ref()?);
        let seed = credential?;
        let who = Who::of(Some(&seed), || browser_session(env))?;
        Some(Self { who, origin, seed })
    }
}

/// Counts retirements; part of every key, and one per process.
static READ_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Stops later reads from joining a request already on the wire: call it when
/// something changed that such a request may not have seen, before asking
/// again. Callers already waiting keep waiting for their answer. It applies to
/// every env of the process.
///
/// A write made through [`Call::unary`] or [`Call::batch`] does this itself
/// when it ends, so only a change learned of another way (a change
/// notification, another client) needs the call.
pub fn retire_reads() {
    READ_EPOCH.fetch_add(1, Ordering::SeqCst);
}

/// Retires the reads on the wire when dropped.
pub(super) struct RetireOnEnd;

impl Drop for RetireOnEnd {
    fn drop(&mut self) {
        retire_reads();
    }
}

/// Held for as long as a call of `idempotency` runs: a call that is no read
/// may have changed what a read on the wire saw, however it ends (answered,
/// failed or abandoned).
pub(super) fn retiring(idempotency: Idempotency) -> Option<RetireOnEnd> {
    // Lazy: a guard built and discarded would retire on drop.
    (idempotency != Idempotency::NoSideEffects).then(|| RetireOnEnd)
}

/// What two calls must agree on to share one request.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    /// `<package.Service>/<Method>`.
    method: String,
    /// The encoded request.
    request: Vec<u8>,
    /// The headers the caller chose, by lower-cased name and value; the
    /// per-call trace context and the time left are never among them.
    headers: Vec<(String, Vec<u8>)>,
    budget: Duration,
    who: Who,
    /// The server the call is made to.
    origin: Arc<str>,
    /// The retirements before this call: see [`retire_reads`].
    epoch: u64,
}

impl Key {
    /// The key of a call of `method` with the encoded `request`, as `who`, to
    /// the server at `origin`, in the language `language` and under
    /// `baggage`, within [`CALL_BUDGET`]. A `background` call keeps its own
    /// marker: its sends carry one.
    pub(super) fn new(
        method: String,
        request: Vec<u8>,
        language: Option<&str>,
        baggage: Option<&Baggage>,
        background: bool,
        who: Who,
        origin: Arc<str>,
    ) -> Self {
        let mut headers = Vec::new();
        if let Some(language) = language {
            headers.push(("accept-language".to_owned(), language.as_bytes().to_vec()));
        }
        if let Some(baggage) = baggage {
            headers.push(("baggage".to_owned(), baggage.as_bytes().to_vec()));
        }
        if background {
            headers.push(("background".to_owned(), Vec::new()));
        }
        Self::with_headers(method, request, headers, CALL_BUDGET, who, origin)
    }

    /// The key over `headers`, in whatever order and case they come.
    fn with_headers(
        method: String,
        request: Vec<u8>,
        mut headers: Vec<(String, Vec<u8>)>,
        budget: Duration,
        who: Who,
        origin: Arc<str>,
    ) -> Self {
        for (name, _) in &mut headers {
            name.make_ascii_lowercase();
        }
        headers.sort();
        Self {
            method,
            request,
            headers,
            budget,
            who,
            origin,
            epoch: READ_EPOCH.load(Ordering::SeqCst),
        }
    }
}

/// Names the call and who makes it, never the request's bytes or what proves
/// the caller.
impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Key")
            .field("method", &self.method)
            .field("request_len", &self.request.len())
            .field("headers", &names)
            .field("budget", &self.budget)
            .field("who", &self.who)
            .finish_non_exhaustive()
    }
}

/// What a flight settles with, read once by each caller.
struct Answer<T> {
    state: Mutex<Settled<T>>,
}

struct Settled<T> {
    outcome: Option<Result<T, ConnectError>>,
    wakers: Vec<Waker>,
}

impl<T: Clone> Answer<T> {
    fn new() -> Self {
        Self {
            state: Mutex::new(Settled {
                outcome: None,
                wakers: Vec::new(),
            }),
        }
    }

    /// Settles the flight, once: the first outcome stays. Wakes every caller
    /// that waits for it.
    fn settle(&self, outcome: Result<T, ConnectError>) {
        let wakers = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.outcome.is_some() {
                return;
            }
            state.outcome = Some(outcome);
            std::mem::take(&mut state.wakers)
        };
        for waker in wakers {
            waker.wake();
        }
    }

    /// Waits for the outcome and answers a copy of it: each caller has its
    /// own response and its own error.
    async fn read(&self) -> Result<T, ConnectError> {
        std::future::poll_fn(|cx| {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(outcome) = &state.outcome {
                return Poll::Ready(outcome.clone());
            }
            if !state.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
                state.wakers.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await
    }
}

/// An answer, whatever type it is of.
#[cfg(not(target_arch = "wasm32"))]
type Erased = Box<dyn Any + Send>;
/// An answer, whatever type it is of.
#[cfg(target_arch = "wasm32")]
type Erased = Box<dyn Any>;

struct Entry {
    id: u64,
    callers: usize,
    /// The `Arc<Answer<T>>` of the flight.
    flight: Erased,
    /// Aborts the request when the entry is dropped; `None` while the flight
    /// is being launched.
    task: Option<Task<()>>,
}

#[derive(Default)]
struct Table {
    next: u64,
    entries: HashMap<Key, Entry>,
}

/// The reads in flight of one env and its clones.
#[derive(Clone, Default)]
pub(super) struct ReadFlights(Arc<Mutex<Table>>);

impl ReadFlights {
    fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Joins the flight of `key`, or launches it with `launch`; `spare` goes
    /// to `launch` and comes back when a flight of another answer type holds
    /// the key and the call can share nothing.
    fn enter<T, S>(
        &self,
        key: Key,
        spare: S,
        launch: impl FnOnce(S, Settle<T>) -> Task<()>,
    ) -> Result<(Arc<Answer<T>>, Hold), S>
    where
        T: Clone + MaybeSend + 'static,
    {
        let (answer, id) = {
            let mut table = self.table();
            if let Some(entry) = table.entries.get_mut(&key) {
                let Some(answer) = entry.flight.downcast_ref::<Arc<Answer<T>>>() else {
                    return Err(spare);
                };
                let answer = Arc::clone(answer);
                entry.callers += 1;
                let id = entry.id;
                return Ok((answer, self.hold(key, id)));
            }
            table.next += 1;
            let id = table.next;
            let answer = Arc::new(Answer::new());
            // Entered before it is launched: a flight that settles at once
            // finds its entry to remove.
            table.entries.insert(
                key.clone(),
                Entry {
                    id,
                    callers: 1,
                    flight: Box::new(Arc::clone(&answer)),
                    task: None,
                },
            );
            (answer, id)
        };
        let settle = Settle {
            flights: self.clone(),
            key: key.clone(),
            id,
            answer: Arc::clone(&answer),
            finished: false,
        };
        // Launched with the lock released: a runtime that is shutting down
        // drops the flight at once, and its `Settle` takes the lock.
        let task = launch(spare, settle);
        let unclaimed = {
            let mut table = self.table();
            match table.entries.get_mut(&key).filter(|entry| entry.id == id) {
                Some(entry) => {
                    entry.task = Some(task);
                    None
                }
                // The flight settled before it was installed; no caller has
                // left yet, so it is not to be aborted.
                None => Some(task),
            }
        };
        if let Some(task) = unclaimed {
            task.detach();
        }
        Ok((answer, self.hold(key, id)))
    }

    fn hold(&self, key: Key, id: u64) -> Hold {
        Hold {
            flights: self.clone(),
            key,
            id,
        }
    }

    /// Removes the entry `id` of `key`, if it is still the one held.
    fn remove(&self, key: &Key, id: u64) -> Option<Entry> {
        let mut table = self.table();
        if table.entries.get(key).is_some_and(|entry| entry.id == id) {
            table.entries.remove(key)
        } else {
            None
        }
    }

    /// Whether `other` is the table `self` is.
    #[cfg(test)]
    pub(super) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The callers waiting on a flight, all flights together.
    #[cfg(test)]
    fn callers(&self) -> usize {
        self.table()
            .entries
            .values()
            .map(|entry| entry.callers)
            .sum()
    }

    #[cfg(test)]
    fn flights(&self) -> usize {
        self.table().entries.len()
    }
}

/// What the flight's task settles through.
struct Settle<T: Clone> {
    flights: ReadFlights,
    key: Key,
    id: u64,
    answer: Arc<Answer<T>>,
    finished: bool,
}

impl<T: Clone> Settle<T> {
    /// Settles the flight with `outcome`. The entry goes first: a call that
    /// arrives once a caller is woken sends a request of its own.
    fn finish(mut self, outcome: Result<T, ConnectError>) {
        self.finished = true;
        self.retire();
        self.answer.settle(outcome);
    }

    /// Takes the entry out of the table. The task is the one running, so it
    /// is let go, not aborted.
    fn retire(&self) {
        let entry = self.flights.remove(&self.key, self.id);
        if let Some(task) = entry.and_then(|entry| entry.task) {
            task.detach();
        }
    }
}

/// A flight that ends without an outcome (its task panicked or was aborted)
/// leaves no caller waiting.
impl<T: Clone> Drop for Settle<T> {
    fn drop(&mut self) {
        if !self.finished {
            self.retire();
            self.answer.settle(Err(refusal::canceled()));
        }
    }
}

/// One caller's place in a flight: the flight is cancelled when the last
/// holder drops.
struct Hold {
    flights: ReadFlights,
    key: Key,
    id: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let abandoned = {
            let mut table = self.flights.table();
            let last = table
                .entries
                .get_mut(&self.key)
                .filter(|entry| entry.id == self.id)
                .is_some_and(|entry| {
                    entry.callers -= 1;
                    entry.callers == 0
                });
            if last {
                table.entries.remove(&self.key)
            } else {
                None
            }
        };
        // Dropped with the lock released: the task it aborts drops its own
        // `Settle`, which takes the lock.
        drop(abandoned);
    }
}

impl Call {
    /// The call of `request` as `caller`, with `walk` its identity, made by the
    /// flight of the calls that ask the same thing as the same caller.
    ///
    /// The shared request runs under the budget and the trace context of the
    /// caller that launched it. A joiner's own, later deadline never extends
    /// the shared request: it can end up to its join delay early. A caller that is
    /// cancelled is told `CANCELED` without the wire facts of the send it
    /// abandoned: the send belongs to the callers that still wait for it.
    pub(super) async fn read_shared<T, F, Fut>(
        self,
        idempotency: Idempotency,
        request: Vec<u8>,
        caller: Caller,
        walk: WalkGuard,
        send: F,
    ) -> Result<T, Error>
    where
        T: Clone + MaybeSend + 'static,
        F: FnMut(super::Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<T, ConnectError>> + MaybeSend + 'static,
    {
        let span = self.walk_span()?;
        let baggage = baggage::parse(self.ctx.baggage.as_deref());
        let Caller { who, origin, seed } = caller;
        let key = Key::new(
            self.route.name(),
            request,
            walk.language(self.env.locale.as_ref()),
            baggage.as_ref(),
            self.env.background,
            who,
            origin,
        );
        let flights = self.env.reads.clone();
        let joined = flights.enter(key, send, |send, settle| {
            let env = self.env.clone();
            let route = self.route;
            let ctx = child_ctx(&span, &self.ctx);
            let deadline = self.deadline;
            let retries = retries_for(idempotency);
            let record = span.recorded_traceparent().is_some();
            let walk = walk.forked();
            rt::spawn(async move {
                let latest = LatestAttempt::default();
                let outcome = Plan {
                    env: &env,
                    route,
                    parent: &ctx,
                    deadline,
                    retries,
                    batch: false,
                    stream: false,
                    record,
                    abort: None,
                    walk: Some(&walk),
                    latest: &latest,
                }
                .run_shared(seed, send)
                .await;
                settle.finish(outcome);
            })
        });
        let (answer, _hold) = match joined {
            Ok(joined) => joined,
            Err(send) => {
                // Another call of the key was made for another answer type.
                span.end(SpanStatus::Unset);
                return self.unary_as(idempotency, Some(&walk), send).await;
            }
        };
        let source: &dyn CredentialSource = &*self.env.credentials;
        let outcome = run::guarded(self.deadline, self.abort.as_ref(), async {
            let answered = answer.read().await?;
            // The answer is delivered to the caller that started as the one
            // who still speaks, whoever else it was shared with.
            let checked = async {
                let guard = walk.get(source, false).await?;
                guard.verify(source).await.map(|_credential| ())
            };
            if let Err(error) = checked.await {
                self.env.refused(&error, Some(&walk), true);
                return Err(error);
            }
            Ok(answered)
        })
        .await;
        match &outcome {
            Ok(_) => span.end(SpanStatus::Ok),
            Err(error) if refusal::is(error, CANCELED) => span.end(SpanStatus::Unset),
            Err(error) => span.fail(&Error::from(error.clone())),
        }
        outcome.map_err(Error::from)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::pin::Pin;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use api_bones_batch::{CredentialAsk, Identity};
    use buffa_types::google::protobuf::StringValue;
    use prost_reflect::prost::Message as _;
    use prost_reflect::prost_types::{
        DescriptorProto, FileDescriptorProto, FileDescriptorSet, MethodDescriptorProto,
        MethodOptions, ServiceDescriptorProto,
    };
    use tokio::sync::Semaphore;

    use super::*;
    use crate::call::AbortFlag;
    use crate::ctx::CallCtx;
    use crate::error::{CALL_BUDGET_ELAPSED, IDENTITY_CHANGED};

    const SERVICE: &str = "acme.v1.Widgets";
    const NO_SIDE_EFFECTS_LEVEL: i32 = 1;
    const IDEMPOTENT_LEVEL: i32 = 2;

    tokio::task_local! {
        /// The credential a caller speaks as, for a test whose callers differ.
        static SPEAKING: Arc<Mutex<Credential>>;
    }

    /// A descriptor set of `acme.v1.Widgets`, built in code: each method is
    /// named with its idempotency level and whether it streams.
    fn descriptor(methods: &[(&str, Option<i32>, bool)]) -> &'static [u8] {
        let message = |name: &str| DescriptorProto {
            name: Some(name.to_owned()),
            ..DescriptorProto::default()
        };
        let method = |(name, level, streams): &(&str, Option<i32>, bool)| MethodDescriptorProto {
            name: Some((*name).to_owned()),
            input_type: Some(".acme.v1.Req".to_owned()),
            output_type: Some(".acme.v1.Res".to_owned()),
            options: level.map(|level| MethodOptions {
                idempotency_level: Some(level),
                ..MethodOptions::default()
            }),
            server_streaming: streams.then_some(true),
            ..MethodDescriptorProto::default()
        };
        let file = FileDescriptorProto {
            name: Some("acme/v1/widgets.proto".to_owned()),
            package: Some("acme.v1".to_owned()),
            syntax: Some("proto3".to_owned()),
            message_type: vec![message("Req"), message("Res")],
            service: vec![ServiceDescriptorProto {
                name: Some("Widgets".to_owned()),
                method: methods.iter().map(method).collect(),
                ..ServiceDescriptorProto::default()
            }],
            ..FileDescriptorProto::default()
        };
        let set = FileDescriptorSet { file: vec![file] };
        Box::leak(set.encode_to_vec().into_boxed_slice())
    }

    /// What the tests call: two reads, the writes the service declares in
    /// each other level, a method with no level and a read that streams.
    fn widgets() -> &'static [u8] {
        static BUILT: OnceLock<&'static [u8]> = OnceLock::new();
        BUILT.get_or_init(|| {
            descriptor(&[
                ("GetWidget", Some(NO_SIDE_EFFECTS_LEVEL), false),
                ("GetGadget", Some(NO_SIDE_EFFECTS_LEVEL), false),
                ("Rename", Some(IDEMPOTENT_LEVEL), false),
                ("Remove", Some(0), false),
                ("Touch", None, false),
                ("Watch", Some(NO_SIDE_EFFECTS_LEVEL), true),
            ])
        })
    }

    /// A credential of `subject` in `org` whose header proves it with `proof`.
    /// The header value is assembled here, never written out.
    fn credential(subject: &str, org: &str, proof: &str) -> Credential {
        let value = ["Bearer", proof].join(" ");
        Credential {
            identity: Identity {
                subject: subject.to_owned(),
                org: org.to_owned(),
            },
            headers: vec![("authorization".to_owned(), value.into_bytes())],
        }
    }

    fn ada() -> Credential {
        credential("ada", "org", "ada-proof")
    }

    /// A page synchronizer that is different for every `tag` and for every
    /// run.
    fn page(tag: &str) -> String {
        format!("sync-{tag}-{}", std::process::id())
    }

    /// `env` bound to a server, as the Layer 2 clients of one env are.
    fn bound(env: &CallEnv) -> CallEnv {
        env.at("https://widgets.example")
            .expect("a server to call")
            .1
    }

    /// An env whose caller is the credential in `current`, unless the call
    /// runs inside [`SPEAKING`], which names its own.
    fn unbound_env_as(current: &Arc<Mutex<Credential>>) -> CallEnv {
        let current = Arc::clone(current);
        CallEnv::new(move |_ask: CredentialAsk| {
            let read = |cell: &Arc<Mutex<Credential>>| {
                cell.lock().unwrap_or_else(PoisonError::into_inner).clone()
            };
            let credential = SPEAKING.try_with(read).unwrap_or_else(|_| read(&current));
            async move { Ok::<_, ConnectError>(credential) }
        })
    }

    /// As [`unbound_env_as`], bound to a server.
    fn env_as(current: &Arc<Mutex<Credential>>) -> CallEnv {
        bound(&unbound_env_as(current))
    }

    fn ada_env() -> CallEnv {
        env_as(&Arc::new(Mutex::new(ada())))
    }

    /// The server a test's sends reach: counts what it is sent, holds each
    /// answer on a gate, refuses the widget `w9` and notes a send that was
    /// dropped before it answered.
    struct Probe {
        started: AtomicUsize,
        cancelled: AtomicUsize,
        gate: Semaphore,
    }

    /// Counts a send that never answered.
    struct Watch<'a> {
        probe: &'a Probe,
        answered: bool,
    }

    impl Drop for Watch<'_> {
        fn drop(&mut self) {
            if !self.answered {
                self.probe.cancelled.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Probe {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                started: AtomicUsize::new(0),
                cancelled: AtomicUsize::new(0),
                gate: Semaphore::new(0),
            })
        }

        fn started(&self) -> usize {
            self.started.load(Ordering::SeqCst)
        }

        fn cancelled(&self) -> usize {
            self.cancelled.load(Ordering::SeqCst)
        }

        async fn answer(&self, id: &str) -> Result<String, ConnectError> {
            self.started.fetch_add(1, Ordering::SeqCst);
            let mut watch = Watch {
                probe: self,
                answered: false,
            };
            self.gate.acquire().await.expect("an open gate").forget();
            watch.answered = true;
            if id == "w9" {
                Err(ConnectError::not_found("no such widget"))
            } else {
                Ok(format!("widget {id}"))
            }
        }
    }

    /// A read in progress. Boxed: the future of a call is large, and a join of
    /// them would carry each inline.
    type Reading = Pin<Box<dyn Future<Output = Result<String, Error>>>>;

    /// `call` as a shared read of the widget `id`, answered by `probe`.
    fn read(
        call: Call,
        descriptor: &'static [u8],
        idempotency: Idempotency,
        id: &str,
        probe: &Arc<Probe>,
    ) -> Reading {
        let request = StringValue {
            value: id.to_owned(),
            ..StringValue::default()
        };
        let probe = Arc::clone(probe);
        let id = id.to_owned();
        Box::pin(async move {
            call.unary_shared(idempotency, descriptor, &request, move |_attempt| {
                let probe = Arc::clone(&probe);
                let id = id.clone();
                async move { probe.answer(&id).await }
            })
            .await
        })
    }

    fn get(env: &CallEnv, id: &str, probe: &Arc<Probe>) -> Reading {
        read(
            env.call(SERVICE, "GetWidget"),
            widgets(),
            Idempotency::NoSideEffects,
            id,
            probe,
        )
    }

    /// Waits until `sends` requests reached the server and `waiting` holds.
    async fn arrived(probe: &Probe, sends: usize, waiting: impl Fn() -> bool) {
        while probe.started() < sends || !waiting() {
            tokio::task::yield_now().await;
        }
    }

    /// As [`arrived`], then lets the server answer what it was sent.
    async fn answer(probe: &Probe, sends: usize, waiting: impl Fn() -> bool) {
        arrived(probe, sends, waiting).await;
        probe.gate.add_permits(sends);
    }

    /// Bounds a test that would otherwise wait for ever for a request that
    /// was never sent.
    async fn within<T>(work: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), work)
            .await
            .expect("the test did not stall")
    }

    /// Runs `first` and `second` together against `probe`, answers both
    /// once each reached the server without a flight in the table, and
    /// checks that each sent its own request. Their outputs.
    async fn unshared<A: Future, B: Future>(
        env: &CallEnv,
        probe: &Probe,
        first: A,
        second: B,
        sent: &str,
    ) -> (A::Output, B::Output) {
        let (a, b, ()) = within(async {
            tokio::join!(
                first,
                second,
                answer(probe, 2, || {
                    assert_eq!(env.reads.flights(), 0);
                    true
                }),
            )
        })
        .await;
        assert_eq!(probe.started(), 2, "{sent}");
        assert_eq!(env.reads.flights(), 0);
        (a, b)
    }

    /// Two identical reads of `method`, made together; how many requests the
    /// server was sent. A shared pair is one request held by two callers.
    async fn together(
        env: &CallEnv,
        descriptor: &'static [u8],
        method: &'static str,
        idempotency: Idempotency,
        shared: bool,
    ) -> usize {
        let probe = Probe::new();
        let (sends, waiting) = if shared { (1, 2) } else { (2, 0) };
        let (first, second, ()) = within(async {
            tokio::join!(
                read(
                    env.call(SERVICE, method),
                    descriptor,
                    idempotency,
                    "w1",
                    &probe
                ),
                read(
                    env.call(SERVICE, method),
                    descriptor,
                    idempotency,
                    "w1",
                    &probe
                ),
                answer(&probe, sends, || env.reads.callers() == waiting),
            )
        })
        .await;
        first.expect("the first read answered");
        second.expect("the second read answered");
        probe.started()
    }

    /// Two reads that differ in one thing; how many requests the server was
    /// sent.
    async fn differing(env: &CallEnv, first: (Call, &str), second: (Call, &str)) -> usize {
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                read(
                    first.0,
                    widgets(),
                    Idempotency::NoSideEffects,
                    first.1,
                    &probe
                ),
                read(
                    second.0,
                    widgets(),
                    Idempotency::NoSideEffects,
                    second.1,
                    &probe
                ),
                answer(&probe, 2, || env.reads.callers() == 2),
            )
        })
        .await;
        a.expect("the first read answered");
        b.expect("the second read answered");
        probe.started()
    }

    #[tokio::test]
    async fn identical_concurrent_reads_of_a_declared_read_send_one_request() {
        let env = ada_env();
        let sends = together(
            &env,
            widgets(),
            "GetWidget",
            Idempotency::NoSideEffects,
            true,
        )
        .await;
        assert_eq!(sends, 1);
    }

    #[tokio::test]
    async fn a_method_that_is_not_a_declared_unary_read_is_never_shared() {
        let env = ada_env();
        let cases = [
            // The descriptor declares another level than the call states.
            ("Rename", Idempotency::Idempotent),
            ("Remove", Idempotency::NonIdempotent),
            ("Touch", Idempotency::Unspecified),
            // The call states a read the descriptor does not declare.
            ("Rename", Idempotency::NoSideEffects),
            ("Remove", Idempotency::NoSideEffects),
            ("Touch", Idempotency::NoSideEffects),
            // The descriptor declares a read, the call states another level.
            ("GetWidget", Idempotency::Idempotent),
            ("GetWidget", Idempotency::Unspecified),
            // A read that streams, and a method the descriptor lacks.
            ("Watch", Idempotency::NoSideEffects),
            ("Missing", Idempotency::NoSideEffects),
        ];
        for (method, idempotency) in cases {
            let sends = together(&env, widgets(), method, idempotency, false).await;
            assert_eq!(sends, 2, "{method} stated as {idempotency:?}");
        }
    }

    #[tokio::test]
    async fn a_descriptor_that_is_absent_or_does_not_decode_shares_nothing() {
        let env = ada_env();
        for descriptor in [&b""[..], &b"not a descriptor set"[..]] {
            // Twice: the second read answers from what the first decoded.
            for _ in 0..2 {
                let sends = together(
                    &env,
                    descriptor,
                    "GetWidget",
                    Idempotency::NoSideEffects,
                    false,
                )
                .await;
                assert_eq!(sends, 2);
            }
        }
    }

    #[tokio::test]
    async fn a_unary_call_that_carries_no_request_is_never_shared() {
        let env = ada_env();
        let probe = Probe::new();
        let call = || {
            let probe = Arc::clone(&probe);
            Box::pin(env.call(SERVICE, "GetWidget").unary(
                Idempotency::NoSideEffects,
                move |_attempt| {
                    let probe = Arc::clone(&probe);
                    async move { probe.answer("w1").await }
                },
            ))
        };
        let (a, b, ()) = within(async {
            tokio::join!(
                call(),
                call(),
                answer(&probe, 2, || env.reads.callers() == 0)
            )
        })
        .await;
        a.expect("answered");
        b.expect("answered");
        assert_eq!(probe.started(), 2);
    }

    #[tokio::test]
    async fn reads_that_differ_in_one_part_send_one_request_each() {
        let env = ada_env();
        let call = |method| env.call(SERVICE, method);
        assert_eq!(
            differing(&env, (call("GetWidget"), "w1"), (call("GetGadget"), "w1")).await,
            2,
            "the method"
        );
        assert_eq!(
            differing(&env, (call("GetWidget"), "w1"), (call("GetWidget"), "w2")).await,
            2,
            "the request"
        );
        assert_eq!(
            differing(
                &env,
                (call("GetWidget"), "w1"),
                (call("GetWidget").in_background(), "w1")
            )
            .await,
            2,
            "the background marker"
        );
        let with_baggage = CallCtx {
            baggage: Some("user=alice".to_owned()),
            ..CallCtx::default()
        };
        let baggaged = CallCtx::with(with_baggage, || call("GetWidget"));
        assert_eq!(
            differing(&env, (call("GetWidget"), "w1"), (baggaged, "w1")).await,
            2,
            "the baggage"
        );
        // Each read of the env's locale answers the next language.
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let spoken = ada_env().with_locale(move || {
            Some(["fr", "pt-BR"][counted.fetch_add(1, Ordering::SeqCst) % 2].to_owned())
        });
        assert_eq!(
            differing(
                &spoken,
                (spoken.call(SERVICE, "GetWidget"), "w1"),
                (spoken.call(SERVICE, "GetWidget"), "w1")
            )
            .await,
            2,
            "the language"
        );
    }

    #[tokio::test]
    async fn reads_equal_in_every_part_share_whatever_their_trace_context_is() {
        let env = ada_env();
        let traced = CallCtx {
            traceparent: Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned()),
            tracestate: Some("vendor=1".to_owned()),
            ..CallCtx::default()
        };
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                read(
                    CallCtx::with(traced, || env.call(SERVICE, "GetWidget")),
                    widgets(),
                    Idempotency::NoSideEffects,
                    "w1",
                    &probe
                ),
                answer(&probe, 1, || env.reads.callers() == 2),
            )
        })
        .await;
        assert_eq!(a.expect("answered"), b.expect("answered"));
        assert_eq!(probe.started(), 1);
    }

    #[tokio::test]
    async fn a_key_made_after_a_write_or_a_retirement_is_another_one() {
        let who = Who::of(Some(&ada()), || None).expect("ada is named");
        let key = || {
            Key::with_headers(
                "acme.v1.Widgets/GetWidget".to_owned(),
                b"w1".to_vec(),
                Vec::new(),
                Duration::from_secs(30),
                who.clone(),
                Arc::from("https://widgets.example/"),
            )
        };
        let before = key();
        drop(retiring(Idempotency::NoSideEffects));
        assert!(key() == before, "a read retired the reads on the wire");
        for write in [Idempotency::Idempotent, Idempotency::Unspecified] {
            let before = key();
            drop(retiring(write));
            assert!(key() != before, "a write left the reads on the wire");
        }
        let before = key();
        retire_reads();
        assert!(key() != before, "retire_reads left the reads on the wire");
        let before = key();
        let batch = CallEnv::anonymous()
            .call(SERVICE, "UpdateWidgetParts")
            .batch(Idempotency::Idempotent, |_| async {
                Ok::<_, ConnectError>(vec![Ok(1_u32)])
            });
        batch.next().await.expect("a chunk");
        assert!(key() != before, "a batch write left the reads on the wire");
    }

    #[test]
    fn a_key_ignores_the_order_and_case_of_equal_headers_and_tells_a_budget_apart() {
        let who = Who::of(Some(&ada()), || None).expect("ada is named");
        let named = |headers: Vec<(&str, &str)>, budget: Duration, origin: &str| {
            Key::with_headers(
                "acme.v1.Widgets/GetWidget".to_owned(),
                b"w1".to_vec(),
                headers
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value.as_bytes().to_vec()))
                    .collect(),
                budget,
                who.clone(),
                Arc::from(origin),
            )
        };
        let budget = Duration::from_secs(30);
        let server = "https://widgets.example/";
        let one = named(
            vec![("accept-language", "fr"), ("baggage", "a=b")],
            budget,
            server,
        );
        let other = named(
            vec![("Baggage", "a=b"), ("Accept-Language", "fr")],
            budget,
            server,
        );
        assert_eq!(one, other);
        assert_ne!(
            one,
            named(
                vec![("accept-language", "fr"), ("baggage", "a=b")],
                budget * 2,
                server
            )
        );
        assert_ne!(one, named(vec![("accept-language", "fr")], budget, server));
        assert_ne!(
            one,
            named(
                vec![("accept-language", "fr"), ("baggage", "a=b")],
                budget,
                "https://gadgets.example/"
            )
        );
    }

    #[tokio::test]
    async fn callers_that_changed_after_the_first_send_their_own_requests() {
        let current = Arc::new(Mutex::new(ada()));
        let env = env_as(&current);
        let probe = Probe::new();
        let (first, second, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                async {
                    arrived(&probe, 1, || true).await;
                    *current.lock().expect("the caller") =
                        credential("grace", "org", "grace-proof");
                    get(&env, "w1", &probe).await
                },
                answer(&probe, 2, || env.reads.callers() == 2),
            )
        })
        .await;
        assert_eq!(probe.started(), 2, "another subject sends its own request");
        assert_eq!(second.expect("grace is answered"), "widget w1");
        // The caller that started as ada is no longer who the source names.
        assert_eq!(first.expect_err("ada is gone").code, IDENTITY_CHANGED);
    }

    #[tokio::test]
    async fn callers_of_one_subject_with_other_credential_headers_or_organizations_do_not_share() {
        for second in [
            credential("ada", "org", "renewed-proof"),
            credential("ada", "other-org", "ada-proof"),
        ] {
            let current = Arc::new(Mutex::new(ada()));
            let env = env_as(&current);
            let probe = Probe::new();
            let renewed = second.identity == ada().identity;
            let (first, other, ()) = within(async {
                tokio::join!(
                    get(&env, "w1", &probe),
                    async {
                        arrived(&probe, 1, || true).await;
                        *current.lock().expect("the caller") = second.clone();
                        get(&env, "w1", &probe).await
                    },
                    answer(&probe, 2, || env.reads.callers() == 2),
                )
            })
            .await;
            assert_eq!(probe.started(), 2);
            other.expect("the second caller is answered");
            // A renewed token is the same caller; another organization is not.
            assert_eq!(first.is_ok(), renewed);
        }
    }

    #[test]
    fn a_caller_is_named_by_its_credential_or_its_browser_synchronizer_and_otherwise_not_at_all() {
        let named = |credential: &Credential, browser: Option<String>| {
            Who::of(Some(credential), || browser)
        };
        let anonymous = Credential::default();
        let held = |tag: &str| Some(page(tag));
        // The credential lane.
        let by_credential = named(&ada(), None).expect("ada is named");
        assert_eq!(Some(by_credential.clone()), named(&ada(), held("x")));
        assert_ne!(
            Some(by_credential),
            named(&credential("ada", "org", "other-proof"), None)
        );
        assert_ne!(
            named(&ada(), None),
            named(&credential("grace", "org", "ada-proof"), None)
        );
        assert_ne!(
            named(&ada(), None),
            named(&credential("ada", "o2", "ada-proof"), None)
        );
        // The browser lane: equal synchronizers share, different ones do not.
        let session = named(&anonymous, held("a")).expect("a page is named");
        assert_eq!(Some(session), named(&anonymous, held("a")));
        assert_ne!(named(&anonymous, held("a")), named(&anonymous, held("b")));
        // Nobody to name.
        assert!(
            named(&anonymous, None).is_none(),
            "no synchronizer, or no browser session"
        );
        assert!(
            named(&credential("ada", "", "ada-proof"), None).is_none(),
            "no organization"
        );
        // A credential that proves itself by a header is never the page's
        // session, however the page names itself.
        let proof = ["proof", "of", "ada"].join("-");
        assert!(
            named(&credential("ada", "", &proof), held("a")).is_none(),
            "a subject without an organization"
        );
        assert!(
            named(&credential("", "", &proof), held("a")).is_none(),
            "headers and nobody"
        );
        assert_ne!(
            named(&credential("", "", &proof), held("a")),
            named(&anonymous, held("a")),
        );
        // Partial identities without any header never take the page's session.
        let bare = |subject: &str, org: &str| Credential {
            identity: Identity {
                subject: subject.to_owned(),
                org: org.to_owned(),
            },
            headers: vec![],
        };
        assert!(
            named(&bare("ada", ""), held("a")).is_none(),
            "a bare subject"
        );
        assert!(
            named(&bare("", "org"), held("a")).is_none(),
            "a bare organization"
        );
        assert!(Who::of(None, || held("x")).is_none());
    }

    #[tokio::test]
    async fn a_caller_that_cannot_be_named_sends_its_own_request() {
        let anonymous = bound(&CallEnv::anonymous());
        let sends = together(
            &anonymous,
            widgets(),
            "GetWidget",
            Idempotency::NoSideEffects,
            false,
        )
        .await;
        assert_eq!(sends, 2, "an empty identity");
        let unreadable = bound(&CallEnv::new(|_ask: CredentialAsk| async {
            Err::<Credential, _>(ConnectError::internal("the keychain is locked"))
        }));
        let probe = Probe::new();
        let (a, b) = within(async {
            tokio::join!(
                get(&unreadable, "w1", &probe),
                get(&unreadable, "w1", &probe)
            )
        })
        .await;
        a.expect_err("refused");
        b.expect_err("refused");
        assert_eq!(
            probe.started(),
            0,
            "a credential that is unread sends nothing"
        );
        assert_eq!(unreadable.reads.flights(), 0);
    }

    #[tokio::test]
    async fn a_joiner_whose_identity_changed_before_delivery_fails_and_the_others_are_answered() {
        let env = ada_env();
        let probe = Probe::new();
        let joiner = Arc::new(Mutex::new(ada()));
        let (first, second, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                SPEAKING.scope(Arc::clone(&joiner), get(&env, "w1", &probe)),
                async {
                    arrived(&probe, 1, || env.reads.callers() == 2).await;
                    *joiner.lock().expect("the joiner") = credential("grace", "org", "grace-proof");
                    probe.gate.add_permits(1);
                },
            )
        })
        .await;
        assert_eq!(probe.started(), 1);
        assert_eq!(first.expect("the other caller is answered"), "widget w1");
        assert_eq!(
            second.expect_err("the joiner changed").code,
            IDENTITY_CHANGED
        );
    }

    /// An env bound to a server whose source answers `first` to its first
    /// read and `later` to every read after it.
    fn env_changing_after_the_first_read(first: Credential, later: Credential) -> CallEnv {
        let reads = Arc::new(AtomicUsize::new(0));
        bound(&CallEnv::new(move |_ask: CredentialAsk| {
            let credential = if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                first.clone()
            } else {
                later.clone()
            };
            async move { Ok::<_, ConnectError>(credential) }
        }))
    }

    #[tokio::test]
    async fn an_identity_change_between_the_first_read_and_the_check_before_the_send_sends_nothing()
    {
        let env =
            env_changing_after_the_first_read(ada(), credential("grace", "org", "grace-proof"));
        let probe = Probe::new();
        probe.gate.add_permits(1);
        let refused = within(get(&env, "w1", &probe)).await;
        assert_eq!(
            refused
                .expect_err("the caller is no longer who it started as")
                .code,
            IDENTITY_CHANGED
        );
        assert_eq!(probe.started(), 0, "nothing is sent under another identity");
        assert_eq!(
            env.reads.flights(),
            0,
            "the refused caller shared with no one"
        );
        assert_eq!(env.reads.callers(), 0);
    }

    #[tokio::test]
    async fn a_credential_that_is_renewed_between_the_reads_is_checked_and_still_shares() {
        // The same subject and organization with a newer proof is the same
        // identity: both callers pass the check and share one request.
        let env = env_changing_after_the_first_read(ada(), credential("ada", "org", "renewed"));
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                get(&env, "w1", &probe),
                answer(&probe, 1, || env.reads.callers() == 2),
            )
        })
        .await;
        assert_eq!(a.expect("answered"), "widget w1");
        assert_eq!(b.expect("answered"), "widget w1");
        assert_eq!(
            probe.started(),
            1,
            "callers of one identity share one request"
        );
    }

    #[tokio::test]
    async fn each_caller_has_its_own_copy_of_the_response_and_of_the_error() {
        let env = ada_env();
        for (id, answered) in [("w1", true), ("w9", false)] {
            let probe = Probe::new();
            let (a, b, ()) = within(async {
                tokio::join!(
                    get(&env, id, &probe),
                    get(&env, id, &probe),
                    answer(&probe, 1, || env.reads.callers() == 2),
                )
            })
            .await;
            assert_eq!(probe.started(), 1);
            if answered {
                let (a, b) = (a.expect("answered"), b.expect("answered"));
                assert_eq!(a, b);
                assert_ne!(a.as_ptr(), b.as_ptr(), "no buffer is shared");
            } else {
                let (mut a, b) = (a.expect_err("refused"), b.expect_err("refused"));
                assert_eq!(a, b);
                a.message.push_str(" and more");
                assert_ne!(a, b, "the other caller did not see the change");
                assert_eq!(a.code, b.code);
            }
        }
    }

    #[tokio::test]
    async fn a_caller_that_aborts_leaves_alone_even_when_it_launched_the_flight() {
        let env = ada_env();
        let probe = Probe::new();
        let abort = AbortFlag::new();
        let (leader, joiner, ()) = within(async {
            tokio::join!(
                read(
                    env.call(SERVICE, "GetWidget").with_abort(abort.clone()),
                    widgets(),
                    Idempotency::NoSideEffects,
                    "w1",
                    &probe
                ),
                get(&env, "w1", &probe),
                async {
                    arrived(&probe, 1, || env.reads.callers() == 2).await;
                    abort.abort();
                    while env.reads.callers() != 1 {
                        tokio::task::yield_now().await;
                    }
                    probe.gate.add_permits(1);
                },
            )
        })
        .await;
        assert_eq!(leader.expect_err("left").code, crate::error::CANCELED);
        assert_eq!(joiner.expect("answered"), "widget w1");
        assert_eq!(probe.started(), 1);
        assert_eq!(probe.cancelled(), 0, "the request outlived its launcher");
    }

    #[tokio::test]
    async fn a_caller_that_is_dropped_leaves_alone() {
        let env = ada_env();
        let probe = Probe::new();
        let (leave, left) = tokio::sync::oneshot::channel::<()>();
        let dropped = async {
            tokio::select! {
                answered = get(&env, "w1", &probe) => Some(answered),
                _ = left => None,
            }
        };
        let (dropped, joiner, ()) = within(async {
            tokio::join!(dropped, get(&env, "w1", &probe), async {
                arrived(&probe, 1, || env.reads.callers() == 2).await;
                leave.send(()).expect("the caller waits");
                while env.reads.callers() != 1 {
                    tokio::task::yield_now().await;
                }
                probe.gate.add_permits(1);
            })
        })
        .await;
        assert!(dropped.is_none());
        assert_eq!(joiner.expect("answered"), "widget w1");
        assert_eq!(probe.cancelled(), 0);
    }

    #[tokio::test]
    async fn the_request_is_cancelled_when_the_last_caller_leaves_and_a_later_call_sends_anew() {
        let env = ada_env();
        let probe = Probe::new();
        let (first, second) = (AbortFlag::new(), AbortFlag::new());
        let call = |abort: &AbortFlag| {
            read(
                env.call(SERVICE, "GetWidget").with_abort(abort.clone()),
                widgets(),
                Idempotency::NoSideEffects,
                "w1",
                &probe,
            )
        };
        let (a, b, ()) = within(async {
            tokio::join!(call(&first), call(&second), async {
                arrived(&probe, 1, || env.reads.callers() == 2).await;
                first.abort();
                second.abort();
                while probe.cancelled() == 0 || env.reads.flights() != 0 {
                    tokio::task::yield_now().await;
                }
            })
        })
        .await;
        assert_eq!(a.expect_err("left").code, crate::error::CANCELED);
        assert_eq!(b.expect_err("left").code, crate::error::CANCELED);
        assert_eq!((probe.started(), probe.cancelled()), (1, 1));
        probe.gate.add_permits(1);
        within(get(&env, "w1", &probe)).await.expect("answered");
        assert_eq!(probe.started(), 2, "a call after the last left sends anew");
    }

    #[tokio::test(start_paused = true)]
    async fn callers_whose_budget_elapsed_leave_and_cancel_the_request() {
        let env = ada_env();
        let probe = Probe::new();
        let (a, b, ()) = tokio::join!(get(&env, "w1", &probe), get(&env, "w1", &probe), async {
            arrived(&probe, 1, || env.reads.callers() == 2).await;
            tokio::time::advance(CALL_BUDGET + Duration::from_secs(1)).await;
        });
        assert_eq!(a.expect_err("late").code, CALL_BUDGET_ELAPSED);
        assert_eq!(b.expect_err("late").code, CALL_BUDGET_ELAPSED);
        while probe.cancelled() == 0 || env.reads.flights() != 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(probe.started(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_joiner_runs_under_the_deadline_of_the_caller_that_launched_the_read() {
        let env = ada_env();
        let probe = Probe::new();
        let head_start = Duration::from_secs(10);
        let (joins, join) = tokio::sync::oneshot::channel::<()>();
        let (a, b, ()) = tokio::join!(
            get(&env, "w1", &probe),
            async {
                join.await.expect("the driver lets the joiner call");
                get(&env, "w1", &probe).await
            },
            async {
                arrived(&probe, 1, || true).await;
                tokio::time::advance(head_start).await;
                joins.send(()).expect("the joiner waits");
                arrived(&probe, 1, || env.reads.callers() == 2).await;
                // The joiner still has about nine seconds of its own budget.
                tokio::time::advance(
                    CALL_BUDGET.saturating_sub(head_start) + Duration::from_secs(1),
                )
                .await;
            }
        );
        assert_eq!(a.expect_err("late").code, CALL_BUDGET_ELAPSED);
        assert_eq!(b.expect_err("cut short").code, CALL_BUDGET_ELAPSED);
        while probe.cancelled() != 1 || env.reads.flights() != 0 {
            tokio::task::yield_now().await;
        }
        probe.gate.add_permits(1);
        within(get(&env, "w1", &probe)).await.expect("answered");
        assert_eq!(
            probe.started(),
            2,
            "a call after the flight ended sends anew"
        );
    }

    #[tokio::test]
    async fn nothing_outlives_a_flight_so_an_identical_call_after_it_settled_sends_again() {
        let env = ada_env();
        let probe = Probe::new();
        probe.gate.add_permits(4);
        for id in ["w1", "w9"] {
            for _ in 0..2 {
                let answered = within(get(&env, id, &probe)).await;
                assert_eq!(answered.is_ok(), id == "w1");
                assert_eq!(env.reads.flights(), 0, "the entry is gone once settled");
                assert_eq!(env.reads.callers(), 0);
            }
        }
        assert_eq!(probe.started(), 4, "each call after a settle sent again");
    }

    #[tokio::test]
    async fn envs_share_with_their_clones_and_never_with_another_env() {
        let current = Arc::new(Mutex::new(ada()));
        let env = env_as(&current);
        let clone = env.clone();
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                get(&clone, "w1", &probe),
                answer(&probe, 1, || env.reads.callers() == 2),
            )
        })
        .await;
        a.expect("answered");
        b.expect("answered");
        assert_eq!(probe.started(), 1, "clones share");

        let other = env_as(&current);
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&env, "w1", &probe),
                get(&other, "w1", &probe),
                answer(&probe, 2, || {
                    env.reads.callers() == 1 && other.reads.callers() == 1
                }),
            )
        })
        .await;
        a.expect("answered");
        b.expect("answered");
        assert_eq!(probe.started(), 2, "two envs do not share");
    }

    #[test]
    fn no_credential_or_synchronizer_value_is_in_what_a_key_shows() {
        let proof = format!("proof-{}", std::process::id());
        let secret = credential("ada", "org", &proof);
        let hex = |bytes: [u8; 32]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .concat()
        };
        let shown = |who: Who, request: &[u8]| {
            let key = Key::new(
                "acme.v1.Widgets/GetWidget".to_owned(),
                request.to_vec(),
                Some("fr"),
                None,
                false,
                who.clone(),
                Arc::from("https://widgets.example/"),
            );
            format!("{key:?} {who:?}")
        };
        let credentialed = shown(Who::of(Some(&secret), || None).expect("named"), b"w1");
        assert!(credentialed.contains("ada"), "{credentialed}");
        assert!(!credentialed.contains(&proof), "{credentialed}");
        assert!(
            !credentialed.contains(&hex(header_hash(&secret.headers))),
            "{credentialed}"
        );
        assert!(
            !credentialed.contains(&format!("{:?}", header_hash(&secret.headers))),
            "{credentialed}"
        );
        let synchronizer = page("secret");
        let paged = shown(
            Who::of(Some(&Credential::default()), || Some(synchronizer.clone())).expect("named"),
            b"w1",
        );
        assert!(!paged.contains(&synchronizer), "{paged}");
        assert!(
            !paged.contains(&hex(digest(synchronizer.as_bytes()))),
            "{paged}"
        );
        assert!(
            !paged.contains(&format!("{:?}", digest(synchronizer.as_bytes()))),
            "{paged}"
        );
    }

    #[tokio::test]
    async fn calls_of_one_env_bound_to_other_servers_never_share_and_an_unbound_env_shares_nothing()
    {
        let current = Arc::new(Mutex::new(ada()));
        let base = unbound_env_as(&current);
        let one = base.at("https://one.example").expect("bound").1;
        let two = base.at("https://two.example").expect("bound").1;
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&one, "w1", &probe),
                get(&two, "w1", &probe),
                answer(&probe, 2, || one.reads.callers() == 2),
            )
        })
        .await;
        a.expect("answered");
        b.expect("answered");
        assert_eq!(probe.started(), 2, "two servers do not share");

        let sends = together(
            &base,
            widgets(),
            "GetWidget",
            Idempotency::NoSideEffects,
            false,
        )
        .await;
        assert_eq!(sends, 2, "an env bound to no server shares nothing");
        assert_eq!(base.reads.flights(), 0);
    }

    #[tokio::test]
    async fn envs_of_other_cookie_jars_never_share_whatever_their_credential() {
        let current = Arc::new(Mutex::new(ada()));
        let base = unbound_env_as(&current);
        let jarred = || {
            let jar =
                api_bones_transport::CookieJar::new("https://widgets.example").expect("origin");
            bound(&base.clone().with_cookie_jar(Some(jar)))
        };
        let (first, second) = (jarred(), jarred());
        let probe = Probe::new();
        let (a, b, ()) = within(async {
            tokio::join!(
                get(&first, "w1", &probe),
                get(&second, "w1", &probe),
                answer(&probe, 2, || {
                    first.reads.callers() == 1 && second.reads.callers() == 1
                }),
            )
        })
        .await;
        a.expect("answered");
        b.expect("answered");
        assert_eq!(probe.started(), 2, "two jars do not share");
    }

    #[tokio::test]
    async fn calls_that_are_not_unary_reads_never_enter_the_table() {
        let env = ada_env();
        let probe = Probe::new();
        let opened = || {
            let probe = Arc::clone(&probe);
            Box::pin(env.call(SERVICE, "Watch").stream(
                Idempotency::NoSideEffects,
                move |_attempt| {
                    let probe = Arc::clone(&probe);
                    async move {
                        probe.answer("w1").await?;
                        Ok(futures_util::stream::iter(vec![Ok::<_, ConnectError>(
                            1_u32,
                        )]))
                    }
                },
            ))
        };
        let (a, b) = unshared(
            &env,
            &probe,
            opened(),
            opened(),
            "each stream opened its own request",
        )
        .await;
        a.expect("opened");
        b.expect("opened");

        let probe = Probe::new();
        let batched = || {
            let probe = Arc::clone(&probe);
            env.call(SERVICE, "GetWidget")
                .batch(Idempotency::NoSideEffects, move |_attempt| {
                    let probe = Arc::clone(&probe);
                    async move {
                        let widget = probe.answer("w1").await?;
                        Ok(vec![Ok(widget)])
                    }
                })
        };
        let (first, second) = (batched(), batched());
        let (a, b) = unshared(
            &env,
            &probe,
            first.next(),
            second.next(),
            "each batch sent its own request",
        )
        .await;
        a.expect("a chunk");
        b.expect("a chunk");

        let probe = Probe::new();
        let listed = || {
            let probe = Arc::clone(&probe);
            let send: crate::call::PageSend<PageAsk, PageAnswer> = Arc::new(
                move |(_, _): (PageAsk, crate::call::Attempt)| -> api_bones_rt::BoxFuture<'static, _> {
                    let probe = Arc::clone(&probe);
                    Box::pin(async move {
                        probe.answer("w1").await?;
                        Ok(api_bones_page::ListResponse {
                            body: PageAnswer,
                            not_modified: false,
                        })
                    })
                },
            );
            env.call(SERVICE, "GetWidget").list(
                Idempotency::NoSideEffects,
                PageAsk,
                send,
                api_bones_page::PageOptions {
                    prefetch: 0,
                    ..api_bones_page::PageOptions::default()
                },
            )
        };
        let (first, second) = (listed(), listed());
        let (a, b) = unshared(
            &env,
            &probe,
            first.next(),
            second.next(),
            "each list sent its own request",
        )
        .await;
        a.expect("a page");
        b.expect("a page");
    }

    /// The request of one page of a list.
    #[derive(Clone)]
    struct PageAsk;

    impl api_bones_page::PagedRequest for PageAsk {
        fn set_page(&mut self, _cursor: &str, _page_size: Option<u32>) {}
    }

    impl api_bones_page::CanonicalPagedRequest for PageAsk {
        fn encode(&self) -> Vec<u8> {
            b"widgets".to_vec()
        }
    }

    /// The one page, and last, of a list.
    struct PageAnswer;

    impl api_bones_page::PagedResponse for PageAnswer {
        type Item = u32;

        fn encoded_len(_: &u32) -> usize {
            1
        }

        fn split(self) -> (Vec<u32>, api_bones_page::PageInfo) {
            (
                vec![1],
                api_bones_page::PageInfo {
                    next_cursor: String::new(),
                    revision: "r1".to_owned(),
                    total: None,
                },
            )
        }
    }

    #[tokio::test]
    async fn a_flight_dropped_as_it_is_launched_leaves_no_entry_and_no_deadlock() {
        let flights = ReadFlights::default();
        let key = Key::new(
            "acme.v1.Widgets/GetWidget".to_owned(),
            b"w1".to_vec(),
            None,
            None,
            false,
            Who::of(Some(&ada()), || None).expect("named"),
            Arc::from("https://widgets.example/"),
        );
        // The launcher drops the flight's `Settle` at once, as a runtime that
        // is shutting down does with a flight it cannot run.
        let entered = flights.enter::<String, ()>(key, (), |(), settle| {
            drop(settle);
            rt::spawn(async {})
        });
        let (answer, _hold) = entered.expect("the key was free");
        assert_eq!(flights.flights(), 0, "the dropped flight retired its entry");
        let error = answer.read().await.expect_err("canceled");
        assert!(refusal::is(&error, CANCELED));
    }
}

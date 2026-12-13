// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! One scenario's server state: its script, the record of what its requests
//! carried, and the gates that park a request so a host can act while the
//! server is in the middle of answering it.
//!
//! A scenario owns a path namespace of its own, so state, revision chains and
//! records never cross from one scenario to the next.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Notify;

use crate::redirect::Second;

/// The longest any blocking operation of the fixture waits.
pub const BOUND: Duration = Duration::from_secs(10);

/// The header the front of the server stamps on every request it routes into
/// a scenario's namespace; the services read the scenario from it.
pub const SCENARIO_HEADER: &str = "x-fixture-scenario";

/// The revision every page of the numbers list carries.
pub const REVISION: &str = "r1";

/// The Connect methods the fixture serves. A request for any other method of
/// the contract is unscripted.
pub const SERVED: &[&str] = &[
    "contract.v1.WidgetsService/GetWidget",
    "contract.v1.WidgetsService/BatchGetWidgets",
    "contract.v1.WidgetsService/ListWidgetParts",
    "contract.v1.NumbersService/ListNoSideEffects",
    "contract.v1.NumbersService/ListIdempotent",
    "contract.v1.NumbersService/List",
    "contract.v1.EventsService/Watch",
    "contract.v1.SessionService/OpenSession",
    "contract.v1.SessionService/WhoAmI",
];

/// The cookie the session service sets and reads.
pub const SESSION_COOKIE: &str = "bw_session";

/// The header a backend for a frontend hands a page its CSRF token in, and
/// the page echoes it back in.
pub const CSRF_HEADER: &str = "x-csrf-token";

/// The CSRF token a `csrf` refusal hands over.
pub const ROTATED_CSRF: &str = "csrf-rotated";

/// The header that relays the identity of a caller from one peer to another.
pub const RELAYED_HEADER: &str = "brefwiz-relayed-credential";

/// The value of the cookie `name` in the `Cookie` header `header`; `None` when
/// the header has no such cookie.
#[must_use]
pub fn cookie_of<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then_some(value)
    })
}

/// The services of the fixture, as a script names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Widgets,
    Numbers,
    Events,
    Session,
}

/// How a scripted refusal answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    // Declaration order is the order a request meets them in.
    Unauthenticated,
    Unavailable,
    Internal,
    ResourceExhausted,
    /// Refused for want of the session's CSRF token, handing over
    /// [`ROTATED_CSRF`].
    Csrf,
}

/// A refusal the script still owes.
#[derive(Debug)]
struct Owed {
    service: Option<Service>,
    kind: Refusal,
    left: usize,
    /// The requests still admitted before the first refusal.
    after: usize,
    retry_after_s: u64,
}

/// What one request carried, as the server saw it.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct Seen {
    /// `Service/Method`, without the package.
    pub method: String,
    /// The `authorization` header; empty when the request carried none.
    pub authorization: String,
    pub traceparent: String,
    /// The `baggage` header; absent when the request carried none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baggage: Option<String>,
    /// The `x-client-sdk` header; absent when the request carried none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_sdk: Option<String>,
    /// The `connect-timeout-ms` header; zero when the request stated none.
    pub timeout_ms: u64,
    /// The page size a list request asked for; zero for any other request or
    /// none asked.
    pub page_size: u32,
    /// Whether the request is a read of the first page of a list.
    pub first_page: bool,
    /// Whether the request offered the revision of a list it already holds.
    pub revision_carried: bool,
    /// The `Cookie` header; empty when the request carried none.
    pub cookie: String,
    /// The CSRF header; empty when the request carried none.
    pub csrf: String,
    /// The header that relays a caller's identity; empty when the request
    /// carried none.
    pub relayed: String,
    /// The `Origin` header; empty when the request carried none.
    pub origin: String,
}

/// A request to park, named by the gate that holds it.
#[derive(Debug)]
struct Gate {
    nth: usize,
    method: Option<String>,
    parked: bool,
    released: bool,
    abandoned: bool,
}

/// How `GetWidget` refuses a widget: the Connect code, whose platform code
/// the SDK reads, and the service code with the argument its message takes.
#[derive(Debug, Clone)]
pub struct WidgetRefusal {
    pub connect: connectrpc::ErrorCode,
    pub info: api_bones::connect::ErrorInfo,
}

#[derive(Debug)]
pub(crate) struct State {
    pub widgets: HashMap<String, String>,
    /// The widgets `GetWidget` refuses, by id, ahead of serving them.
    pub refused_widgets: HashMap<String, WidgetRefusal>,
    /// The kind of each widget, by id; empty for a widget with none.
    pub kinds: HashMap<String, String>,
    /// How long `GetWidget` takes to answer, in milliseconds.
    pub widget_delay_ms: u64,
    /// The `baggage` header every widget answer carries.
    pub answer_baggage: Option<String>,
    /// The server every call is redirected to.
    pub second: Option<Second>,
    /// The pages the numbers server serves; the cursor `cN` names page `N`.
    pub pages: Vec<Vec<u32>>,
    /// The pages of parts each widget has; the cursor `cN` names page `N`.
    pub parts: HashMap<String, Vec<Vec<String>>>,
    pub page_delay_ms: u64,
    pub ticks: u32,
    pub tick_ms: u64,
    /// Whether the events stream refuses as unauthenticated in place of its
    /// second tick.
    pub refuse_after_tick: bool,
    /// The connections the scenario's other address accepted.
    pub alt_connections: usize,
    /// The service and zero-based page whose cursor is refused as expired.
    pub expire: Option<(Service, usize)>,
    /// Whether the numbers server answers bytes no decoder reads.
    pub garble: bool,
    /// The sessions `OpenSession` opened, in order.
    pub sessions: Vec<String>,
    /// The sessions the script revoked: a request on one is unauthenticated.
    pub revoked: HashSet<String>,
    pub seen: Vec<Seen>,
    /// The number of requests seen when the script last marked a window.
    pub mark: usize,
    owed: Vec<Owed>,
    /// The streams the server still refuses without processing them.
    unprocessed_owed: usize,
    /// The streams the server refused without processing them.
    pub unprocessed: usize,
    gates: HashMap<String, Gate>,
    in_flight: usize,
    last_activity: Instant,
    /// The requests whose caller dropped them while a gate held them, so that
    /// none was answered.
    abandoned: Vec<Abandoned>,
    /// What went wrong that no observation names; the end of the scenario is
    /// red while any is left.
    faults: Vec<String>,
}

/// A request its caller dropped before the server answered it.
#[derive(Debug)]
struct Abandoned {
    method: String,
    /// The cursor of a list request; `None` for any other request.
    cursor: Option<String>,
}

/// Which abandoned request an observation asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Dropped<'a> {
    /// The read of the page at this cursor.
    Cursor(&'a str),
    /// A request of this method.
    Method(&'a str),
}

impl Dropped<'_> {
    fn matches(self, request: &Abandoned) -> bool {
        match self {
            Self::Cursor(cursor) => request.cursor.as_deref() == Some(cursor),
            Self::Method(method) => request.method == method,
        }
    }
}

impl std::fmt::Display for Dropped<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cursor(cursor) => write!(f, "cursor {cursor:?}"),
            Self::Method(method) => write!(f, "a call to {method:?}"),
        }
    }
}

/// The seen record and the owed refusal one request meets on arrival.
#[non_exhaustive]
pub struct Arrival<'a> {
    pub service: Service,
    pub method: &'a str,
    pub authorization: String,
    pub traceparent: String,
    pub baggage: Option<String>,
    pub client_sdk: Option<String>,
    pub timeout_ms: u64,
    pub page_size: u32,
    pub first_page: bool,
    pub revision_carried: bool,
    pub cookie: String,
    pub csrf: String,
    pub relayed: String,
    pub origin: String,
}

/// What admitting a request decided.
pub struct Admitted {
    /// Keeps the request counted as in flight until it is dropped.
    pub guard: InFlight,
    /// The gate that parks this request, if one does.
    pub hold: Option<String>,
    /// How the request is refused, if the script owes a refusal.
    pub refusal: Option<(Refusal, u64)>,
}

/// One scenario of the fixture.
#[derive(Debug)]
pub struct Scenario {
    pub slug: String,
    pub program_sha256: String,
    state: Mutex<State>,
    changed: Notify,
}

/// A request counted as in flight; the server is not quiet while one lives.
pub struct InFlight(Arc<Scenario>);

impl InFlight {
    /// Records that the request did something, so the server is not yet quiet.
    pub fn touch(&self) {
        self.0.lock().last_activity = Instant::now();
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        {
            let mut state = self.0.lock();
            state.in_flight = state.in_flight.saturating_sub(1);
            state.last_activity = Instant::now();
        }
        self.0.changed.notify_waiters();
    }
}

/// Marks a parked request as abandoned when the caller drops it before the
/// gate is released.
struct Parked<'a> {
    scenario: &'a Scenario,
    gate: &'a str,
    method: &'a str,
    cursor: Option<&'a str>,
    done: bool,
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        eprintln!(
            "sdk-call-fixture: scenario {}: park of {} at gate {:?} dropped, done={}",
            self.scenario.slug, self.method, self.gate, self.done
        );
        if self.done {
            return;
        }
        {
            let mut state = self.scenario.lock();
            if let Some(gate) = state.gates.get_mut(self.gate) {
                gate.parked = false;
                gate.abandoned = true;
            }
            state.abandoned.push(Abandoned {
                method: self.method.to_owned(),
                cursor: self.cursor.map(str::to_owned),
            });
        }
        self.scenario.changed.notify_waiters();
    }
}

impl Scenario {
    #[must_use]
    pub fn new(slug: String, program_sha256: String) -> Arc<Self> {
        Arc::new(Self {
            slug,
            program_sha256,
            state: Mutex::new(State {
                widgets: HashMap::new(),
                refused_widgets: HashMap::new(),
                kinds: HashMap::new(),
                widget_delay_ms: 0,
                answer_baggage: None,
                second: None,
                pages: Vec::new(),
                parts: HashMap::new(),
                page_delay_ms: 0,
                ticks: 0,
                alt_connections: 0,
                tick_ms: 0,
                refuse_after_tick: false,
                expire: None,
                garble: false,
                sessions: Vec::new(),
                revoked: HashSet::new(),
                seen: Vec::new(),
                mark: 0,
                owed: Vec::new(),
                unprocessed_owed: 0,
                unprocessed: 0,
                gates: HashMap::new(),
                in_flight: 0,
                last_activity: Instant::now(),
                abandoned: Vec::new(),
                faults: Vec::new(),
            }),
            changed: Notify::new(),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("the scenario is never poisoned")
    }

    /// Runs `f` over the scenario's state.
    pub(crate) fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let out = f(&mut self.lock());
        self.changed.notify_waiters();
        out
    }

    /// Records a fault the end of the scenario reports.
    pub fn fault(&self, text: String) {
        self.with(|state| state.faults.push(text));
    }

    /// Owes `first` refusals of `kind`, to `service` alone or to every one,
    /// after admitting `after` requests.
    pub(crate) fn owe(
        &self,
        service: Option<Service>,
        kind: Refusal,
        first: usize,
        after: usize,
        retry_after_s: u64,
    ) {
        self.with(|state| {
            state.owed.push(Owed {
                service,
                kind,
                left: first,
                after,
                retry_after_s,
            });
        });
    }

    /// Owes `first` streams refused without being processed.
    pub(crate) fn owe_unprocessed(&self, first: usize) {
        self.with(|state| state.unprocessed_owed += first);
    }

    /// Spends an owed refusal of an unprocessed stream; whether any was owed.
    pub(crate) fn take_unprocessed(&self) -> bool {
        self.with(|state| {
            let owed = state.unprocessed_owed > 0;
            state.unprocessed_owed = state.unprocessed_owed.saturating_sub(1);
            owed
        })
    }

    /// Records the request and decides how it goes on: counted as in flight,
    /// parked by a gate, or refused.
    #[must_use]
    pub fn admit(self: &Arc<Self>, arrival: &Arrival<'_>) -> Admitted {
        let mut state = self.lock();
        state.in_flight += 1;
        state.last_activity = Instant::now();
        state.seen.push(Seen {
            method: arrival.method.to_owned(),
            authorization: arrival.authorization.clone(),
            traceparent: arrival.traceparent.clone(),
            baggage: arrival.baggage.clone(),
            client_sdk: arrival.client_sdk.clone(),
            timeout_ms: arrival.timeout_ms,
            page_size: arrival.page_size,
            first_page: arrival.first_page,
            revision_carried: arrival.revision_carried,
            cookie: arrival.cookie.clone(),
            csrf: arrival.csrf.clone(),
            relayed: arrival.relayed.clone(),
            origin: arrival.origin.clone(),
        });
        let method = arrival.method;
        let arrived = state.seen.iter().filter(|s| s.method == method).count();
        let total = state.seen.len();
        let hold = state
            .gates
            .iter()
            .find(|(_, gate)| {
                !gate.parked
                    && !gate.released
                    && gate.nth
                        == if gate.method.is_some() {
                            arrived
                        } else {
                            total
                        }
                    && gate.method.as_deref().is_none_or(|m| m == method)
            })
            .map(|(name, _)| name.clone());
        let refusal = state.next_refusal(arrival.service);
        drop(state);
        self.changed.notify_waiters();
        Admitted {
            guard: InFlight(Arc::clone(self)),
            hold,
            refusal,
        }
    }

    /// Parks the request at `gate` until it is released; bounded.
    pub async fn park(&self, gate: &str, method: &str, cursor: Option<&str>) {
        eprintln!(
            "sdk-call-fixture: scenario {}: {method} parked at gate {gate:?}",
            self.slug
        );
        self.with(|state| {
            if let Some(gate) = state.gates.get_mut(gate) {
                gate.parked = true;
            }
        });
        let mut parked = Parked {
            scenario: self,
            gate,
            method,
            cursor,
            done: false,
        };
        let released = self
            .wait_until(|state| state.gates.get(gate).is_none_or(|g| g.released))
            .await;
        parked.done = true;
        if !released {
            self.fault(format!(
                "gate {gate:?} held a request for {} s without a release",
                BOUND.as_secs()
            ));
            self.with(|state| {
                if let Some(gate) = state.gates.get_mut(gate) {
                    gate.released = true;
                    gate.parked = false;
                }
            });
        }
    }

    /// Opens a session: its id, which the cookie the server sets carries.
    pub(crate) fn open_session(&self) -> String {
        self.with(|state| {
            let session = format!("s{}", state.sessions.len() + 1);
            state.sessions.push(session.clone());
            session
        })
    }

    /// Whether the script revoked `session`.
    pub(crate) fn session_revoked(&self, session: &str) -> bool {
        self.with(|state| state.revoked.contains(session))
    }

    /// Revokes a session the server opened: its requests are refused as
    /// unauthenticated from now on.
    pub(crate) fn revoke_session(&self, session: &str) -> Result<(), String> {
        self.with(|state| {
            if !state.sessions.iter().any(|s| s == session) {
                return Err(format!("the server opened no session {session:?}"));
            }
            state.revoked.insert(session.to_owned());
            Ok(())
        })
    }

    /// Arms the gate `name` to park the `nth` request, of `method` when named.
    pub(crate) fn hold(
        &self,
        name: &str,
        nth: usize,
        method: Option<String>,
    ) -> Result<(), String> {
        if nth == 0 {
            return Err("a gate holds the 1st request or a later one".to_owned());
        }
        self.with(|state| {
            let passed = match method.as_deref() {
                Some(m) => state.seen.iter().filter(|s| s.method == m).count(),
                None => state.seen.len(),
            };
            if passed >= nth {
                return Err(format!(
                    "request {nth} already arrived: {passed} seen before the gate"
                ));
            }
            state.gates.insert(
                name.to_owned(),
                Gate {
                    nth,
                    method,
                    parked: false,
                    released: false,
                    abandoned: false,
                },
            );
            Ok(())
        })
    }

    /// Waits until a request is parked at `name`.
    pub(crate) async fn await_held(&self, name: &str) -> Result<(), String> {
        let held = self
            .wait_until(|state| {
                state
                    .gates
                    .get(name)
                    .is_some_and(|g| g.parked || g.abandoned)
            })
            .await;
        if !held {
            return Err(format!(
                "no request was parked at gate {name:?} within {} s",
                BOUND.as_secs()
            ));
        }
        let abandoned = self.with(|state| state.gates.get(name).is_some_and(|g| g.abandoned));
        if abandoned {
            return Err(format!(
                "the request parked at gate {name:?} was abandoned by its caller"
            ));
        }
        Ok(())
    }

    /// Waits until the caller has dropped the parked request `wanted` names;
    /// bounded.
    pub(crate) async fn await_aborted(&self, wanted: Dropped<'_>) -> Result<(), String> {
        let seen = self
            .wait_until(|state| state.abandoned.iter().any(|r| wanted.matches(r)))
            .await;
        if seen {
            Ok(())
        } else {
            Err(format!(
                "the server never saw {wanted} aborted within {} s",
                BOUND.as_secs()
            ))
        }
    }

    /// Lets the request parked at `name` go on, and any later one pass.
    pub(crate) fn release(&self, name: &str) -> Result<(), String> {
        self.with(|state| match state.gates.get_mut(name) {
            Some(gate) => {
                gate.released = true;
                Ok(())
            }
            None => Err(format!("no gate {name:?} to release")),
        })
    }

    /// Waits until no request has been in flight for `quiet`.
    pub(crate) async fn settle(&self, quiet: Duration) -> Result<(), String> {
        if quiet > BOUND {
            return Err(format!("a quiet of {quiet:?} exceeds {BOUND:?}"));
        }
        let settled = tokio::time::timeout(BOUND, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let (busy, since) = {
                    let state = self.lock();
                    (state.in_flight > 0, state.last_activity)
                };
                if busy {
                    changed.await;
                    continue;
                }
                let quiet_at = since + quiet;
                if Instant::now() >= quiet_at {
                    return;
                }
                tokio::select! {
                    () = tokio::time::sleep_until(quiet_at.into()) => {}
                    () = changed => {}
                }
            }
        })
        .await;
        settled.map_err(|_| format!("the server was not quiet for {quiet:?} within {BOUND:?}"))
    }

    /// Waits until `ready` holds of the state; false when the bound passes.
    async fn wait_until(&self, ready: impl Fn(&State) -> bool) -> bool {
        tokio::time::timeout(BOUND, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if ready(&self.lock()) {
                    return;
                }
                changed.await;
            }
        })
        .await
        .is_ok()
    }

    /// Ends the scenario: why it is red, if it is.
    ///
    /// # Errors
    /// Why the scenario is red.
    pub fn end(&self) -> Result<(), String> {
        let state = self.lock();
        let mut why = state.faults.clone();
        for (name, gate) in &state.gates {
            if gate.parked && !gate.released {
                why.push(format!("gate {name:?} still holds a request"));
            }
        }
        if why.is_empty() {
            Ok(())
        } else {
            Err(why.join("; "))
        }
    }
}

impl State {
    /// The refusal the script owes the next request to `service`, spent.
    fn next_refusal(&mut self, service: Service) -> Option<(Refusal, u64)> {
        let mut order: Vec<usize> = (0..self.owed.len()).collect();
        order.sort_by_key(|&i| self.owed[i].kind);
        for i in order {
            let owed = &mut self.owed[i];
            if owed.left > 0 && owed.service.is_none_or(|s| s == service) {
                if owed.after > 0 {
                    owed.after -= 1;
                    continue;
                }
                owed.left -= 1;
                return Some((owed.kind, owed.retry_after_s));
            }
        }
        None
    }

    /// The requests since the last mark.
    #[must_use]
    pub fn marked(&self) -> &[Seen] {
        &self.seen[self.mark.min(self.seen.len())..]
    }
}

/// Every scenario the server holds, by token.
#[derive(Debug, Default)]
pub struct Registry {
    scenarios: Mutex<HashMap<String, Arc<Scenario>>>,
    /// The token of the scenario opened last: the one a call to a page origin
    /// (a path with no token) belongs to.
    latest: Mutex<Option<String>>,
}

impl Registry {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Scenario>>> {
        self.scenarios
            .lock()
            .expect("the registry is never poisoned")
    }

    /// Opens a scenario under a token no other scenario has.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the registry.
    #[must_use]
    pub fn open(&self, slug: String, program_sha256: String) -> (String, Arc<Scenario>) {
        let mut scenarios = self.lock();
        let token = loop {
            let candidate = fresh_token();
            if !scenarios.contains_key(&candidate) {
                break candidate;
            }
        };
        let scenario = Scenario::new(slug, program_sha256);
        scenarios.insert(token.clone(), Arc::clone(&scenario));
        drop(scenarios);
        *self.latest.lock().expect("the registry is never poisoned") = Some(token.clone());
        (token, scenario)
    }

    #[must_use]
    pub fn get(&self, token: &str) -> Option<Arc<Scenario>> {
        self.lock().get(token).cloned()
    }

    /// The token of the scenario opened last, while it is open.
    ///
    /// # Panics
    ///
    /// If a thread panicked while it held the registry.
    #[must_use]
    pub fn current(&self) -> Option<String> {
        let latest = self
            .latest
            .lock()
            .expect("the registry is never poisoned")
            .clone()?;
        self.lock().contains_key(&latest).then_some(latest)
    }

    /// Removes the scenario under `token`.
    #[must_use]
    pub fn close(&self, token: &str) -> Option<Arc<Scenario>> {
        self.lock().remove(token)
    }
}

/// A token no one can guess: the namespace is also the credential of the
/// control plane.
fn fresh_token() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let state = RandomState::new();
    let mut high = state.build_hasher();
    high.write_u8(1);
    let mut low = state.build_hasher();
    low.write_u8(2);
    format!("t-{:016x}{:016x}", high.finish(), low.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_of_finds_the_named_cookie_among_several() {
        assert_eq!(
            cookie_of("a=1; bw_session=s7; b=2", "bw_session"),
            Some("s7")
        );
        assert_eq!(cookie_of("bw_session=s1", "bw_session"), Some("s1"));
    }

    #[test]
    fn cookie_of_is_none_without_the_cookie_or_a_pair() {
        assert_eq!(cookie_of("a=1; b=2", "bw_session"), None);
        assert_eq!(cookie_of("bw_session", "bw_session"), None);
        assert_eq!(cookie_of("", "bw_session"), None);
    }

    #[test]
    fn open_session_numbers_sessions_in_order() {
        let scenario = Scenario::new("s".into(), "00".into());
        assert_eq!(scenario.open_session(), "s1");
        assert_eq!(scenario.open_session(), "s2");
    }

    #[test]
    fn revoke_session_revokes_a_known_session_only() {
        let scenario = Scenario::new("s".into(), "00".into());
        let session = scenario.open_session();
        assert!(!scenario.session_revoked(&session));
        scenario.revoke_session(&session).unwrap();
        assert!(scenario.session_revoked(&session));
        let error = scenario.revoke_session("ghost").unwrap_err();
        assert!(error.contains("ghost"), "{error}");
        assert!(!scenario.session_revoked("ghost"));
    }

    #[tokio::test]
    async fn a_parked_request_its_caller_drops_is_seen_aborted() {
        let scenario = Scenario::new("s".into(), "00".into());
        scenario.hold("g", 1, None).unwrap();
        let parked = tokio::spawn({
            let scenario = Arc::clone(&scenario);
            async move {
                scenario.park("g", "WidgetsService/GetWidget", None).await;
            }
        });
        scenario.await_held("g").await.unwrap();
        parked.abort();
        scenario
            .await_aborted(Dropped::Method("WidgetsService/GetWidget"))
            .await
            .unwrap();
        let why = scenario.await_held("g").await.unwrap_err();
        assert!(why.contains("abandoned"), "{why}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_nobody_dropped_is_not_seen_aborted() {
        let scenario = Scenario::new("s".into(), "00".into());
        for (wanted, named) in [
            (Dropped::Method("WidgetsService/GetWidget"), "a call to"),
            (Dropped::Cursor("c1"), "cursor"),
        ] {
            let why = scenario.await_aborted(wanted).await.unwrap_err();
            assert!(why.contains(named) && why.contains("never saw"), "{why}");
        }
    }

    #[test]
    fn a_dropped_request_is_named_by_its_method_or_its_cursor() {
        let page = Abandoned {
            method: "NumbersService/ListNoSideEffects".into(),
            cursor: Some("c1".into()),
        };
        assert!(Dropped::Cursor("c1").matches(&page));
        assert!(Dropped::Method("NumbersService/ListNoSideEffects").matches(&page));
        assert!(!Dropped::Cursor("c2").matches(&page));
        assert!(!Dropped::Method("WidgetsService/GetWidget").matches(&page));
    }

    #[test]
    fn registry_current_is_the_last_opened_while_open() {
        let registry = Registry::default();
        assert_eq!(registry.current(), None);
        let (first, _) = registry.open("a".into(), "00".into());
        assert_eq!(registry.current(), Some(first.clone()));
        let (second, _) = registry.open("b".into(), "00".into());
        assert_eq!(registry.current(), Some(second.clone()));
        let _ = registry.close(&first);
        assert_eq!(registry.current(), Some(second.clone()));
        let _ = registry.close(&second);
        assert_eq!(registry.current(), None);
    }
}

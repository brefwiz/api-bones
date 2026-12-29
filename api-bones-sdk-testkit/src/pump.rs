// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The pump between the Rust steps and a foreign dispatcher.
//!
//! The steps [`Core::send`] a command and wait for its report; the foreign
//! side [`Core::next`]s: it hands in the report of the command it ran (or its
//! first `hello`, or a `pull`) and, for a `hello` or a `pull`, receives the
//! next command. A report settles the command of its id and returns at once,
//! so one puller and one coroutine per command never serialise the commands
//! of a step that joins several calls or reads a handle while another call
//! cancels it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use api_bones_sdk::lane::HostSlot;
use sha2::{Digest as _, Sha256};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};

use crate::census::{self, Provenance, owed_idioms};
use crate::host::{Interfaces, LaneHost};
use crate::wire::{self, pb};

/// How long a command waits for its report before the lane gives up on it.
pub const REPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// The `sdk_surfaces` surface of the error-catalog loading feature; a lane that
/// executes it is owed `catalogs`.
pub const CATALOG_SURFACE: &str = "sdk-error-catalogs-loading";

/// The surface whose exports ask interfaces the caller implements.
pub const HOST_INTERFACE_SURFACE: &str = "sdk-host-interface";

/// The surface whose exports open a client over another client.
pub const CLIENT_CONSTRUCTOR_SURFACE: &str = "sdk-client-constructor";

/// The surface whose exports hand back objects the caller keeps.
const SDK_OBJECT_SURFACE: &str = "sdk-object";

/// The surface of a second wrapper package's typed refusal.
const PEER_REFUSAL_SURFACE: &str = "sdk-peer-refusal";

/// What a call of an export hands back, which decides the idiom the census
/// counts for it and for the reads of its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One awaited result, or a static.
    Await,
    /// A list of pages.
    List,
    /// A batch of per-id outcomes.
    Batch,
    /// A stream of items.
    Stream,
}

impl Shape {
    /// The idiom of [`crate::census::IDIOMS`] a call of this shape exercises.
    #[must_use]
    pub fn idiom(self) -> &'static str {
        match self {
            Self::Await => "await",
            Self::List => "list",
            Self::Batch => "batch",
            Self::Stream => "stream",
        }
    }
}

/// One export of the contract: what it returns and the `sdk_surfaces` surface
/// that exports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Declared {
    name: String,
    shape: Shape,
    surface: String,
}

/// The exports a lane may dispatch, each with the shape of what it returns and
/// the surface that names it: the content of `l2-methods.json`. A lane is held
/// to the exports of the surfaces whose contract it executes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contract {
    exports: Vec<Declared>,
    /// The surfaces whose contract the lane executes; none holds the lane to
    /// every export.
    executed: Option<BTreeSet<String>>,
}

impl Contract {
    /// A contract of `exports` that name no surface: every export is required
    /// until [`Contract::executing`] names the surfaces a lane executes, and
    /// none is then.
    #[must_use]
    pub fn new<S: Into<String>>(exports: impl IntoIterator<Item = (S, Shape)>) -> Self {
        Self::surfaced(
            exports
                .into_iter()
                .map(|(export, shape)| (export, shape, String::new())),
        )
    }

    /// A contract of `exports`, each with the surface that names it.
    #[must_use]
    pub fn surfaced<N: Into<String>, U: Into<String>>(
        exports: impl IntoIterator<Item = (N, Shape, U)>,
    ) -> Self {
        Self {
            exports: exports
                .into_iter()
                .map(|(name, shape, surface)| Declared {
                    name: name.into(),
                    shape,
                    surface: surface.into(),
                })
                .collect(),
            executed: None,
        }
    }

    /// The contract the documents `documents` declare together: each is the
    /// `l2-methods.json` a wrapper's emitter writes, a `methods` list of
    /// `export`, `surface` and `kind`. A lane that drives several wrapper
    /// packages gives one document for each.
    ///
    /// # Errors
    /// No document, what is wrong with one of them (it does not parse, has no
    /// methods, or declares an export without a name or a surface, or of a kind
    /// the lane cannot carry), and an export name declared twice.
    pub fn from_methods(documents: &[&str]) -> Result<Self, String> {
        if documents.is_empty() {
            return Err("no l2-methods.json is given".to_owned());
        }
        let mut claimed = BTreeSet::new();
        let mut exports = Vec::new();
        for methods in documents {
            let document: serde_json::Value = serde_json::from_str(methods)
                .map_err(|error| format!("l2-methods.json does not parse: {error}"))?;
            let methods = document["methods"]
                .as_array()
                .ok_or_else(|| "l2-methods.json has no `methods` list".to_owned())?;
            for method in methods {
                let export = method["export"].as_str().ok_or_else(|| {
                    format!("a method of l2-methods.json has no export: {method}")
                })?;
                let surface = method["surface"].as_str().ok_or_else(|| {
                    format!("export {export} of l2-methods.json names no surface")
                })?;
                let shape = match method["kind"].as_str() {
                    Some("unary" | "sync") => Shape::Await,
                    Some("list") => Shape::List,
                    Some("batch") => Shape::Batch,
                    Some("stream") => Shape::Stream,
                    other => return Err(format!("export {export} is of kind {other:?}")),
                };
                if !claimed.insert(export.to_owned()) {
                    return Err(format!("export {export} is claimed twice"));
                }
                exports.push((export.to_owned(), shape, surface.to_owned()));
            }
        }
        Ok(Self::surfaced(exports))
    }

    /// The SHA-256, in hex, of what the contract declares and what the lane
    /// executes of it, whatever the order the exports were declared in: what
    /// binds the evidence of a pass to the contract it was judged against.
    #[must_use]
    pub fn digest(&self) -> String {
        let mut exports: Vec<_> = self
            .exports
            .iter()
            .map(|d| (d.name.as_str(), d.shape.idiom(), d.surface.as_str()))
            .collect();
        exports.sort_unstable();
        let canonical = serde_json::json!({"exports": exports, "executed": self.executed});
        format!("{:x}", Sha256::digest(canonical.to_string()))
    }

    /// Whether the lane executes the contract of `surface`.
    #[must_use]
    pub fn executes(&self, surface: &str) -> bool {
        self.executed
            .as_ref()
            .is_none_or(|executed| executed.contains(surface))
    }

    /// The factories of `guards` whose surface the lane executes.
    fn owed_guards(&self, guards: &[pb::GuardDecl]) -> Vec<String> {
        guards
            .iter()
            .filter(|guard| self.executes(&guard.surface))
            .map(|guard| guard.factory.clone())
            .collect()
    }

    /// The contract held to the exports of `surfaces`: the surfaces whose
    /// contract the lane executes. An export of another surface may be carried
    /// but is never required.
    ///
    /// # Errors
    /// An empty set of surfaces: a lane that executes no surface requires no
    /// export, so every census and greeting against it would pass owing
    /// nothing.
    pub fn executing<S: Into<String>>(
        mut self,
        surfaces: impl IntoIterator<Item = S>,
    ) -> Result<Self, String> {
        let surfaces: BTreeSet<String> = surfaces.into_iter().map(Into::into).collect();
        if surfaces.is_empty() {
            return Err(
                "the lane executes no surface, so its contract would require no export; \
                 the features in its scope name no surface of SPEC.md"
                    .to_owned(),
            );
        }
        self.executed = Some(surfaces);
        Ok(self)
    }

    /// The shape of `export`; none when the contract does not declare it.
    #[must_use]
    pub fn shape(&self, export: &str) -> Option<Shape> {
        self.exports
            .iter()
            .find(|declared| declared.name == export)
            .map(|declared| declared.shape)
    }

    /// The names of every export the contract declares, in declaration order.
    #[must_use]
    pub fn exports(&self) -> Vec<&str> {
        self.exports
            .iter()
            .map(|declared| declared.name.as_str())
            .collect()
    }

    /// Whether the lane is owed the error catalogs: it executes the surface of
    /// the loading feature, which only a lane that formats and loads catalogs
    /// itself can run. Never read from the lane's own hello.
    #[must_use]
    pub fn catalogs(&self) -> bool {
        self.executed
            .as_ref()
            .is_some_and(|surfaces| surfaces.contains(CATALOG_SURFACE))
    }

    /// The idioms the census of a run owes: those of
    /// [`census::owed_idioms`] that a required export can exercise (`batch`
    /// needs a batch export; `list`, `prefetch`, `first_page` and `resume_at`
    /// need a list; `stream` needs a stream; `cancel`, `span` and `drop` need
    /// any one of those shapes), except that a lane executing
    /// [`HOST_INTERFACE_SURFACE`] alone owes
    /// [`census::HOST_INTERFACE_IDIOMS`], the ones that contract exercises, one
    /// executing [`CLIENT_CONSTRUCTOR_SURFACE`] alone owes
    /// [`census::CLIENT_CONSTRUCTOR_IDIOMS`], one executing `sdk-object` alone
    /// owes [`census::SDK_OBJECT_IDIOMS`], one executing `sdk-peer-refusal`
    /// alone owes `await` alone, its one export being a call that refuses, and
    /// a lane whose surfaces publish no export and owe no catalogs owes `await`
    /// alone.
    #[must_use]
    pub fn owed_idioms(&self) -> Vec<&'static str> {
        let alone = |surface: &str| {
            self.executed
                .as_ref()
                .is_some_and(|surfaces| surfaces.len() == 1 && surfaces.contains(surface))
        };
        if alone(HOST_INTERFACE_SURFACE) {
            census::HOST_INTERFACE_IDIOMS.to_vec()
        } else if alone(CLIENT_CONSTRUCTOR_SURFACE) {
            census::CLIENT_CONSTRUCTOR_IDIOMS.to_vec()
        } else if alone(SDK_OBJECT_SURFACE) {
            census::SDK_OBJECT_IDIOMS.to_vec()
        } else if alone(PEER_REFUSAL_SURFACE)
            || (self.executed.is_some() && self.required().is_empty() && !self.catalogs())
        {
            vec![Shape::Await.idiom()]
        } else {
            self.exercisable(owed_idioms(self.catalogs()))
        }
    }

    /// The idioms of `idioms` that the shape of a required export can
    /// exercise: a step cannot read a handle no export hands back.
    fn exercisable(&self, mut idioms: Vec<&'static str>) -> Vec<&'static str> {
        let shapes: Vec<Shape> = self
            .required()
            .into_iter()
            .filter_map(|export| self.shape(export))
            .collect();
        let list = shapes.contains(&Shape::List);
        let batch = shapes.contains(&Shape::Batch);
        let stream = shapes.contains(&Shape::Stream);
        idioms.retain(|idiom| match *idiom {
            "list" | "prefetch" | "first_page" | "resume_at" => list,
            "batch" => batch,
            "stream" => stream,
            "cancel" | "span" | "drop" => list || batch || stream,
            _ => true,
        });
        idioms
    }

    /// The names of the exports the lane must carry and call, in declaration
    /// order: those whose surface the lane executes, or every export when no
    /// surface set was given.
    #[must_use]
    pub fn required(&self) -> Vec<&str> {
        self.exports
            .iter()
            .filter(|declared| {
                self.executed
                    .as_ref()
                    .is_none_or(|surfaces| surfaces.contains(&declared.surface))
            })
            .map(|declared| declared.name.as_str())
            .collect()
    }
}

/// The surfaces of the `sdk_surfaces` mapping of `spec_md` whose `contract` is
/// one of `contracts`, so the lane that executes those features executes those
/// surfaces. `spec_md` is `SPEC.md`: YAML front matter, or YAML throughout.
///
/// # Errors
/// A `spec_md` whose front matter is not YAML, and a contract no surface owns.
pub fn surfaces_of_contracts<S: AsRef<str>>(
    spec_md: &str,
    contracts: &[S],
) -> Result<BTreeSet<String>, String> {
    let front = match spec_md.strip_prefix("---\n") {
        Some(rest) => rest.find("\n---").map_or(rest, |end| &rest[..=end]),
        None => spec_md,
    };
    let document: serde_yaml::Value = serde_yaml::from_str(front)
        .map_err(|why| format!("SPEC.md front matter is not YAML: {why}"))?;
    let owners: Vec<(&str, &str)> = document
        .get("sdk_surfaces")
        .and_then(serde_yaml::Value::as_mapping)
        .into_iter()
        .flatten()
        .filter_map(|(id, stanza)| Some((id.as_str()?, stanza.get("contract")?.as_str()?)))
        .collect();
    contracts
        .iter()
        .map(|contract| {
            owners
                .iter()
                .find(|(_, owned)| *owned == contract.as_ref())
                .map(|(id, _)| (*id).to_owned())
                .ok_or_else(|| {
                    format!(
                        "no sdk_surfaces surface has the contract {}",
                        contract.as_ref()
                    )
                })
        })
        .collect()
}

/// Why a command got no report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lost {
    /// The run was ended: a malformed or mismatched foreign side, or a finish.
    Ended(String),
    /// The foreign side did not answer in time.
    Silent(String),
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended(why) | Self::Silent(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Lost {}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The name a lane answers `Lane::name` with.
fn lane_name(declared: &str) -> &'static str {
    match declared {
        "ffi" => "ffi",
        "kotlin" => "kotlin",
        "typescript" => "typescript",
        "swift" => "swift",
        "go" => "go",
        _ => "foreign",
    }
}

/// The pump of one run.
pub struct Core {
    contract: Contract,
    timeout: Duration,
    ids: AtomicU64,
    hosts: Mutex<Hosts>,
    /// The hosts each client, object or handle id keeps registered.
    holders: Mutex<HashMap<u64, Vec<u64>>>,
    host_ids: AtomicU64,
    interfaces: Interfaces,
    shapes: Mutex<HashMap<u64, Shape>>,
    sender: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    commands: AsyncMutex<mpsc::UnboundedReceiver<Vec<u8>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<pb::Report>>>,
    hello: watch::Sender<Option<Arc<pb::Hello>>>,
    name: Arc<OnceLock<&'static str>>,
    ended: OnceLock<String>,
}

/// The registered hosts, and the ids of those that were and no longer are.
#[derive(Default)]
struct Hosts {
    live: HashMap<u64, Arc<LaneHost>>,
    forgotten: HashSet<u64>,
}

impl fmt::Debug for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Core")
            .field("lane", &self.name.get())
            .field("ended", &self.ended.get())
            .finish_non_exhaustive()
    }
}

impl Core {
    /// A pump of a run that must dispatch `contract`.
    #[must_use]
    pub fn new(contract: Contract) -> Arc<Self> {
        Self::with_report_timeout(contract, REPORT_TIMEOUT)
    }

    /// A pump whose commands wait `timeout` for their report.
    #[must_use]
    pub fn with_report_timeout(contract: Contract, timeout: Duration) -> Arc<Self> {
        let (sender, commands) = mpsc::unbounded_channel();
        Arc::new(Self {
            contract,
            timeout,
            ids: AtomicU64::new(1),
            hosts: Mutex::default(),
            holders: Mutex::default(),
            host_ids: AtomicU64::new(1),
            interfaces: Interfaces::default(),
            shapes: Mutex::default(),
            sender: Mutex::new(Some(sender)),
            commands: AsyncMutex::new(commands),
            pending: Mutex::default(),
            hello: watch::channel(None).0,
            name: Arc::default(),
            ended: OnceLock::new(),
        })
    }

    /// The cell the lane's name is written to once the foreign side said hello.
    #[must_use]
    pub fn name_cell(&self) -> Arc<OnceLock<&'static str>> {
        Arc::clone(&self.name)
    }

    /// The exports the run must dispatch.
    #[must_use]
    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    /// The lane the foreign side named; `foreign` before it said hello.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name.get().copied().unwrap_or("foreign")
    }

    /// Why the run was ended, once it was.
    #[must_use]
    pub fn ended(&self) -> Option<&str> {
        self.ended.get().map(String::as_str)
    }

    /// The foreign side's `hello`, once it came.
    ///
    /// # Errors
    /// When the harness ended or was dropped before it did.
    pub async fn ready(&self) -> Result<Arc<pb::Hello>, Lost> {
        let mut hello = self.hello.subscribe();
        loop {
            if let Some(why) = self.ended() {
                return Err(Lost::Ended(why.to_owned()));
            }
            if let Some(hello) = hello.borrow_and_update().clone() {
                return Ok(hello);
            }
            if hello.changed().await.is_err() {
                return Err(Lost::Ended("the harness was dropped".to_owned()));
            }
        }
    }

    /// Makes `host` the one the foreign side reaches with the returned id.
    pub fn register_host(&self, host: Arc<LaneHost>) -> u64 {
        let id = self.host_ids.fetch_add(1, Ordering::SeqCst);
        locked(&self.hosts).live.insert(id, host);
        id
    }

    /// The host registered under `id`.
    #[must_use]
    pub fn host(&self, id: u64) -> Option<Arc<LaneHost>> {
        locked(&self.hosts).live.get(&id).cloned()
    }

    /// Whether a host was registered under `id` and has since been forgotten.
    pub(crate) fn forgot_host(&self, id: u64) -> bool {
        locked(&self.hosts).forgotten.contains(&id)
    }

    /// Has `owner` keep the host `host` registered.
    pub(crate) fn hold(&self, owner: u64, host: u64) {
        locked(&self.holders).entry(owner).or_default().push(host);
    }

    /// Has `owner` keep every host one of the ids `from` keeps. Id 0 is the
    /// exports no client owns, which keep none.
    pub(crate) fn hold_as(&self, owner: u64, from: &[u64]) {
        if owner == 0 {
            return;
        }
        let mut holders = locked(&self.holders);
        let hosts: Vec<u64> = from
            .iter()
            .filter_map(|id| holders.get(id))
            .flatten()
            .copied()
            .collect();
        if !hosts.is_empty() {
            let held = holders.entry(owner).or_default();
            held.extend(hosts);
            held.sort_unstable();
            held.dedup();
        }
    }

    /// Stops `owner` keeping hosts; a host no id keeps any longer is forgotten.
    pub(crate) fn let_go(&self, owner: u64) {
        let mut holders = locked(&self.holders);
        for host in holders.remove(&owner).unwrap_or_default() {
            if !holders.values().any(|held| held.contains(&host)) {
                self.forget_host(host);
            }
        }
    }

    /// Forgets the host registered under `id`.
    pub(crate) fn forget_host(&self, id: u64) {
        let mut hosts = locked(&self.hosts);
        if hosts.live.remove(&id).is_some() {
            hosts.forgotten.insert(id);
        }
    }

    /// Makes `slot` the host interface the foreign side asks under the
    /// returned id, which no client host shares.
    pub fn register_interface(&self, slot: HostSlot) -> u64 {
        let id = self.host_ids.fetch_add(1, Ordering::SeqCst);
        self.interfaces.register(id, slot);
        id
    }

    pub(crate) fn interfaces(&self) -> &Interfaces {
        &self.interfaces
    }

    /// Remembers that handle `handle` was opened by a call of `shape`.
    pub fn note_handle(&self, handle: u64, shape: Shape) {
        locked(&self.shapes).insert(handle, shape);
    }

    /// The shape of the call that opened `handle`.
    #[must_use]
    pub fn handle_shape(&self, handle: u64) -> Option<Shape> {
        locked(&self.shapes).get(&handle).copied()
    }

    /// Forgets `handle`.
    pub fn forget_handle(&self, handle: u64) {
        self.interfaces.release(handle);
        locked(&self.shapes).remove(&handle);
        self.let_go(handle);
    }

    /// Sends `op` to the foreign side and waits for its report.
    ///
    /// # Errors
    /// [`Lost`] when the run ended, or the foreign side did not answer within
    /// the timeout.
    pub async fn send(&self, op: pb::command::Op) -> Result<pb::Report, Lost> {
        let (id, report) = self.submit(op)?;
        self.await_report(id, report).await
    }

    /// Sends `op` to the foreign side: the id of the command, and the receiver
    /// [`Core::await_report`] reads its report from.
    ///
    /// # Errors
    /// [`Lost`] when no command can be sent.
    pub fn submit(
        &self,
        op: pb::command::Op,
    ) -> Result<(u64, oneshot::Receiver<pb::Report>), Lost> {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        let (settle, report) = oneshot::channel();
        locked(&self.pending).insert(id, settle);
        let sent = locked(&self.sender)
            .as_ref()
            .is_some_and(|sender| sender.send(wire::encode_command(id, op)).is_ok());
        if !sent {
            self.withdraw(id);
            return Err(Lost::Ended(
                self.ended()
                    .unwrap_or("the run is over: no command can be sent")
                    .to_owned(),
            ));
        }
        Ok((id, report))
    }

    /// The report of command `id`.
    ///
    /// # Errors
    /// [`Lost`] when the run ended, or the foreign side did not answer within
    /// the timeout.
    pub async fn await_report(
        &self,
        id: u64,
        report: oneshot::Receiver<pb::Report>,
    ) -> Result<pb::Report, Lost> {
        match tokio::time::timeout(self.timeout, report).await {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(_)) => Err(Lost::Ended(
                self.ended()
                    .unwrap_or("the report of the command was dropped")
                    .to_owned(),
            )),
            Err(_) => {
                self.withdraw(id);
                Err(Lost::Silent(format!(
                    "the foreign lane {} sent no report for command {id} within {:?}",
                    self.name(),
                    self.timeout
                )))
            }
        }
    }

    /// Stops waiting for command `id`: a report it still sends is ignored.
    pub fn withdraw(&self, id: u64) {
        locked(&self.pending).remove(&id);
    }

    /// The foreign side's turn: `report` is its `hello`, a `pull` or the
    /// result of a command. A `hello` and a `pull` receive the next command,
    /// `None` once the run is finished; a result settles its command and
    /// returns `None` at once.
    pub async fn next(&self, report: &[u8]) -> Option<Vec<u8>> {
        match wire::decode_report(report) {
            Ok(report) => match report.outcome {
                Some(pb::report::Outcome::Hello(hello)) => {
                    self.greet(*hello);
                    self.pull().await
                }
                Some(pb::report::Outcome::Pull(_)) => self.pull().await,
                _ => {
                    self.settle(report);
                    None
                }
            },
            Err(error) => {
                self.end(2, &error.0);
                self.pull().await
            }
        }
    }

    async fn pull(&self) -> Option<Vec<u8>> {
        self.commands.lock().await.recv().await
    }

    fn settle(&self, report: pb::Report) {
        let waiting = locked(&self.pending).remove(&report.id);
        if let Some(waiting) = waiting {
            let _ = waiting.send(report);
        }
    }

    fn greet(&self, hello: pb::Hello) {
        if self.hello.borrow().is_some() {
            return;
        }
        let declared: BTreeSet<&str> = hello.exports.iter().map(String::as_str).collect();
        let known: BTreeSet<&str> = self.contract.exports().into_iter().collect();
        let owed: BTreeSet<&str> = self.contract.required().into_iter().collect();
        let missing: Vec<_> = owed.difference(&declared).copied().collect();
        let extra: Vec<_> = declared.difference(&known).copied().collect();
        if !missing.is_empty() || !extra.is_empty() {
            self.end(
                2,
                &format!(
                    "the dispatch of lane {} is stale: it lacks the exports {missing:?} and carries {extra:?} the contract does not declare",
                    hello.lane
                ),
            );
            return;
        }
        let expected = self.contract.catalogs();
        if expected && !hello.catalogs {
            self.end(
                2,
                &format!(
                    "the dispatch of lane {} says catalogs: false, but the features in its scope require catalogs: true",
                    hello.lane
                ),
            );
            return;
        }
        let idioms: BTreeSet<&str> = hello.idioms.iter().map(String::as_str).collect();
        // A lane that carries catalogs the scope does not run is judged by its
        // own declaration: the census owes it nothing it does not execute.
        let owed: BTreeSet<&str> = owed_idioms(expected || hello.catalogs)
            .into_iter()
            .collect();
        if idioms != owed {
            let missing: Vec<_> = owed.difference(&idioms).copied().collect();
            self.end(
                2,
                &format!(
                    "the dispatch of lane {} declares idioms other than the lane's: lacks {missing:?}",
                    hello.lane
                ),
            );
            return;
        }
        let _ = self.name.set(lane_name(&hello.lane));
        census::global().owe_guards(self.contract.owed_guards(&hello.guards));
        census::global().set_provenance(Provenance {
            lane: hello.lane.clone(),
            package: hello.package.clone(),
            version: hello.version.clone(),
            runtime: hello.runtime.clone(),
            dispatch_sha256: hello.dispatch_sha256.clone(),
        });
        self.hello.send_replace(Some(Arc::new(hello)));
    }

    /// Ends the run with `exit_code` for `why`; a run ends once, with the first
    /// reason.
    pub fn end(&self, exit_code: i32, why: &str) {
        let _ = self.ended.set(why.to_owned());
        self.finish(exit_code);
        self.hello.send_replace(None);
    }

    /// Sends the foreign side its last command, `finish`, and closes the
    /// pump: nothing is sent after it and every waiting command is lost.
    pub fn finish(&self, exit_code: i32) {
        let sender = locked(&self.sender).take();
        if let Some(sender) = sender {
            let id = self.ids.fetch_add(1, Ordering::SeqCst);
            let _ = sender.send(wire::finish_command(id, exit_code));
        }
        locked(&self.pending).clear();
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use buffa::Message as _;

    use super::*;
    use crate::census::IDIOMS;

    pub(crate) fn contract() -> Contract {
        Contract::new([("a__get", Shape::Await), ("a__list", Shape::List)])
    }

    pub(crate) fn hello(lane: &str, exports: &[&str], idioms: &[&str]) -> Vec<u8> {
        pb::Report {
            outcome: Some(pb::report::Outcome::Hello(Box::new(pb::Hello {
                lane: lane.to_owned(),
                package: "pkg".to_owned(),
                version: "1.2.3".to_owned(),
                runtime: "rt".to_owned(),
                dispatch_sha256: "abc".to_owned(),
                exports: exports.iter().map(|s| (*s).to_owned()).collect(),
                idioms: idioms.iter().map(|s| (*s).to_owned()).collect(),
                ..pb::Hello::default()
            }))),
            ..pb::Report::default()
        }
        .encode_to_vec()
    }

    pub(crate) fn good_hello() -> Vec<u8> {
        hello("kotlin", &["a__get", "a__list"], &IDIOMS)
    }

    /// The hello of a foreign side that advertises catalogs and every owed idiom.
    pub(crate) fn catalog_advertising_hello() -> pb::Hello {
        pb::Hello {
            lane: "kotlin".to_owned(),
            exports: vec!["a__get".to_owned(), "a__list".to_owned()],
            idioms: owed_idioms(true).into_iter().map(str::to_owned).collect(),
            catalogs: true,
            ..pb::Hello::default()
        }
    }

    pub(crate) fn pull() -> Vec<u8> {
        pb::Report {
            outcome: Some(pb::report::Outcome::Pull(Box::default())),
            ..pb::Report::default()
        }
        .encode_to_vec()
    }

    pub(crate) fn answer(id: u64, outcome: pb::report::Outcome) -> Vec<u8> {
        pb::Report {
            id,
            outcome: Some(outcome),
            ..pb::Report::default()
        }
        .encode_to_vec()
    }

    pub(crate) fn gc() -> pb::command::Op {
        pb::command::Op::Gc(Box::default())
    }

    pub(crate) fn command(bytes: &[u8]) -> pb::Command {
        pb::Command::decode_from_slice(bytes).expect("a command")
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{answer, command, contract, gc, good_hello, hello, pull};
    use super::*;
    use crate::census::IDIOMS;

    #[test]
    fn a_shape_names_its_idiom_and_the_contract_looks_up_shapes_and_exports() {
        assert_eq!(
            [Shape::Await, Shape::List, Shape::Batch, Shape::Stream].map(Shape::idiom),
            ["await", "list", "batch", "stream"]
        );
        let contract = contract();
        assert_eq!(contract.shape("a__list"), Some(Shape::List));
        assert_eq!(contract.shape("nope"), None);
        assert_eq!(contract.exports(), ["a__get", "a__list"]);
        assert_eq!(Contract::default().exports(), Vec::<&str>::new());
    }

    #[test]
    fn a_contract_is_read_from_the_methods_document_of_the_wrapper() {
        let contract = Contract::from_methods(&[
            r#"{"methods":[{"export":"a__get","surface":"s","kind":"unary"},
            {"export":"a__sync","surface":"s","kind":"sync"},
            {"export":"a__list","surface":"s","kind":"list"},
            {"export":"a__batch","surface":"t","kind":"batch"},
            {"export":"a__watch","surface":"t","kind":"stream"}]}"#,
        ])
        .expect("a contract");
        assert_eq!(
            contract.exports(),
            ["a__get", "a__sync", "a__list", "a__batch", "a__watch"]
        );
        assert_eq!(contract.shape("a__sync"), Some(Shape::Await));
        assert_eq!(contract.shape("a__list"), Some(Shape::List));
        assert_eq!(contract.shape("a__batch"), Some(Shape::Batch));
        assert_eq!(contract.shape("a__watch"), Some(Shape::Stream));
        assert_eq!(contract.required(), contract.exports());
        assert_eq!(
            contract
                .clone()
                .executing(["t"])
                .expect("a surface")
                .required(),
            ["a__batch", "a__watch"]
        );
        assert_eq!(
            contract
                .clone()
                .executing(["s", "t"])
                .expect("surfaces")
                .required(),
            contract.exports()
        );
        let none = contract
            .executing(Vec::<String>::new())
            .expect_err("an empty set of surfaces is no lane");
        assert!(none.contains("executes no surface"), "{none}");
    }

    #[test]
    fn the_documents_of_two_packages_are_one_contract_that_owes_the_calls_of_both() {
        let one = r#"{"methods":[{"export":"a__get","surface":"s","kind":"unary"}]}"#;
        let two = r#"{"methods":[{"export":"a__seed","surface":"t","kind":"unary"}]}"#;
        let contract = Contract::from_methods(&[one, two]).expect("a contract");
        assert_eq!(contract.required(), ["a__get", "a__seed"]);

        let census = census::Census::default();
        census
            .record(
                "get",
                "typescript",
                census::Subject::Export("a__get".into()),
            )
            .report();
        census.set_provenance(Provenance {
            lane: "typescript".into(),
            ..Provenance::default()
        });
        let red = census
            .finish(&contract.required(), &[], None)
            .expect_err("a package with no call");
        assert_eq!(red.exports, ["a__seed"]);

        let twice = Contract::from_methods(&[one, one]).expect_err("claimed twice");
        assert!(twice.contains("a__get is claimed twice"), "{twice}");
        let none = Contract::from_methods(&[]).expect_err("no document");
        assert!(none.contains("no l2-methods.json"), "{none}");
    }

    #[test]
    fn an_export_that_names_no_surface_is_required_until_surfaces_are_given() {
        let contract = contract();
        assert_eq!(contract.required(), ["a__get", "a__list"]);
        assert_eq!(
            contract.executing(["s"]).expect("a surface").required(),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn a_document_that_is_not_a_contract_names_what_is_wrong() {
        let parse = Contract::from_methods(&["{"]).expect_err("not json");
        assert!(parse.contains("does not parse"), "{parse}");
        let none = Contract::from_methods(&["{}"]).expect_err("no methods");
        assert!(none.contains("no `methods`"), "{none}");
        let nameless =
            Contract::from_methods(&[r#"{"methods":[{"kind":"list"}]}"#]).expect_err("no export");
        assert!(nameless.contains("has no export"), "{nameless}");
        let unplaced =
            Contract::from_methods(&[r#"{"methods":[{"export":"a__b","kind":"list"}]}"#])
                .expect_err("no surface");
        assert!(
            unplaced.contains("a__b") && unplaced.contains("no surface"),
            "{unplaced}"
        );
        let kind = Contract::from_methods(&[
            r#"{"methods":[{"export":"a__b","surface":"s","kind":"push"}]}"#,
        ])
        .expect_err("unknown kind");
        assert!(kind.contains("a__b"), "{kind}");
    }

    #[test]
    fn the_surfaces_of_contracts_are_read_from_the_spec() {
        let spec = "---\nsdk_surfaces:\n  one:\n    contract: f/one.feature\n  two:\n    contract: f/two.feature\n    targets: {rust: {}}\n  bare: {}\n---\n# body\nsdk_surfaces: [\n";
        assert_eq!(
            surfaces_of_contracts(spec, &["f/two.feature", "f/one.feature"]),
            Ok(["one", "two"].map(str::to_owned).into())
        );
        assert_eq!(
            surfaces_of_contracts(
                "sdk_surfaces:\n  yaml:\n    contract: f/y.feature\n",
                &["f/y.feature"]
            ),
            Ok(["yaml".to_owned()].into())
        );
        let none: [&str; 0] = [];
        assert_eq!(surfaces_of_contracts(spec, &none), Ok(BTreeSet::new()));
        let unowned = surfaces_of_contracts(spec, &["f/none.feature"]).expect_err("no owner");
        assert!(unowned.contains("f/none.feature"), "{unowned}");
        let unmapped =
            surfaces_of_contracts("service: x\n", &["f/one.feature"]).expect_err("no mapping");
        assert!(unmapped.contains("f/one.feature"), "{unmapped}");
        let broken = surfaces_of_contracts("sdk_surfaces: [\n", &none).expect_err("not yaml");
        assert!(broken.contains("not YAML"), "{broken}");
    }

    #[test]
    fn a_lane_is_named_for_the_foreign_side_or_foreign() {
        assert_eq!(
            ["ffi", "kotlin", "typescript", "swift", "go", "cobol"].map(lane_name),
            ["ffi", "kotlin", "typescript", "swift", "go", "foreign"]
        );
    }

    #[test]
    fn the_lost_displays_its_reason() {
        assert_eq!(Lost::Ended("over".to_owned()).to_string(), "over");
        assert_eq!(Lost::Silent("mute".to_owned()).to_string(), "mute");
    }

    #[tokio::test]
    async fn a_hello_is_answered_with_the_first_command_and_names_the_lane() {
        let core = Core::new(contract());
        assert_eq!(core.name(), "foreign");
        let waiting = {
            let core = Arc::clone(&core);
            tokio::spawn(async move { core.send(gc()).await })
        };
        let first = core.next(&good_hello()).await.expect("a command");
        let sent = command(&first);
        assert!(matches!(sent.op, Some(pb::command::Op::Gc(_))));
        assert_eq!(core.name(), "kotlin");
        assert_eq!(core.ready().await.expect("ready").lane, "kotlin");
        assert_eq!(census::global().provenance().lane, "kotlin");
        assert_eq!(
            core.next(&answer(sent.id, pb::report::Outcome::Unit(Box::default())))
                .await,
            None
        );
        let report = waiting.await.expect("joins").expect("a report");
        assert_eq!(report.id, sent.id);
        assert!(format!("{core:?}").contains("kotlin"));
    }

    #[tokio::test]
    async fn a_pull_waits_for_the_next_command_and_finish_closes_the_pump() {
        let core = Core::new(contract());
        let pulling = {
            let core = Arc::clone(&core);
            tokio::spawn(async move { core.next(&pull()).await })
        };
        let sender = {
            let core = Arc::clone(&core);
            tokio::spawn(async move { core.send(gc()).await })
        };
        let first = pulling.await.expect("joins").expect("a command");
        let sent = command(&first);
        core.settle(pb::Report {
            id: sent.id,
            ..pb::Report::default()
        });
        sender.await.expect("joins").expect("answered");
        core.finish(5);
        let last = core.next(&pull()).await.expect("finish");
        let Some(pb::command::Op::Finish(finish)) = command(&last).op else {
            panic!("not a finish");
        };
        assert_eq!(finish.exit_code, 5);
        assert_eq!(core.next(&pull()).await, None);
        let refused = core.send(gc()).await.expect_err("closed");
        assert!(matches!(refused, Lost::Ended(_)), "{refused}");
    }

    /// Why a dispatch of `lane` that carries `exports` ends the run of
    /// `contract`; none when the greeting is accepted.
    fn greeted(contract: &Contract, exports: &[&str]) -> Option<String> {
        let core = Core::new(contract.clone());
        core.greet(pb::Hello {
            lane: "typescript".to_owned(),
            exports: exports.iter().map(|e| (*e).to_owned()).collect(),
            idioms: IDIOMS.iter().map(|i| (*i).to_owned()).collect(),
            ..pb::Hello::default()
        });
        core.ended().map(str::to_owned)
    }

    #[test]
    fn only_the_guard_factories_of_executed_surfaces_are_owed() {
        let guard = |factory: &str, surface: &str| pb::GuardDecl {
            factory: factory.to_owned(),
            surface: surface.to_owned(),
            ..pb::GuardDecl::default()
        };
        let guards = [
            guard("requireAuth", "middleware"),
            guard("requireOther", "elsewhere"),
        ];
        assert_eq!(
            contract().owed_guards(&guards),
            ["requireAuth", "requireOther"]
        );
        let narrowed = contract().executing(["middleware"]).expect("a surface");
        assert_eq!(narrowed.owed_guards(&guards), ["requireAuth"]);
    }

    #[test]
    fn a_hello_may_omit_an_export_of_a_surface_the_lane_does_not_execute() {
        let contract = Contract::surfaced([
            ("a__get", Shape::Await, "run"),
            ("a__open", Shape::Await, "other"),
        ])
        .executing(["run"])
        .expect("a surface");
        assert_eq!(greeted(&contract, &["a__get"]), None);
        // A dispatch may carry the exports of a surface the lane does not
        // execute, but must carry every one of the surfaces it does.
        assert_eq!(greeted(&contract, &["a__get", "a__open"]), None);
        let lacking = greeted(&contract, &["a__open"]).expect("a stale dispatch");
        assert!(lacking.contains("a__get"), "{lacking}");
        let unknown = greeted(&contract, &["a__get", "other"]).expect("a stale dispatch");
        assert!(unknown.contains("other"), "{unknown}");
    }

    #[tokio::test]
    async fn a_hello_whose_exports_differ_from_the_contract_ends_the_run() {
        let core = Core::new(contract());
        let reply = core
            .next(&hello("kotlin", &["a__get", "stale"], &IDIOMS))
            .await
            .expect("finish");
        let Some(pb::command::Op::Finish(finish)) = command(&reply).op else {
            panic!("not a finish");
        };
        assert_eq!(finish.exit_code, 2);
        let why = core.ended().expect("ended");
        assert!(why.contains("stale") && why.contains("a__list"), "{why}");
        let lost = core.ready().await.expect_err("never ready");
        assert!(matches!(lost, Lost::Ended(_)));
    }

    /// The idioms only a list, batch or stream export can exercise.
    const LIST_BATCH_STREAM_IDIOMS: [&str; 9] = [
        "list",
        "prefetch",
        "first_page",
        "resume_at",
        "batch",
        "stream",
        "cancel",
        "span",
        "drop",
    ];

    /// `export` beside a list, a batch and a stream export of surface `run`.
    fn beside_every_shape(export: (&str, Shape, &str)) -> Contract {
        Contract::surfaced([
            export,
            ("run__list", Shape::List, "run"),
            ("run__batch", Shape::Batch, "run"),
            ("run__stream", Shape::Stream, "run"),
        ])
    }

    /// The owed idioms of a full lane less `absent`.
    fn without(absent: &[&str], catalogs: bool) -> Vec<&'static str> {
        owed_idioms(catalogs)
            .into_iter()
            .filter(|idiom| !absent.contains(idiom))
            .collect()
    }

    #[test]
    fn a_lane_owes_the_idioms_the_shapes_of_its_required_exports_exercise() {
        let owed = |shape: Shape| {
            Contract::surfaced([("a__get", Shape::Await, "run"), ("a__x", shape, "run")])
                .owed_idioms()
        };
        assert_eq!(
            owed(Shape::Await),
            without(&LIST_BATCH_STREAM_IDIOMS, false)
        );
        assert_eq!(owed(Shape::List), without(&["batch", "stream"], false));
        assert_eq!(
            owed(Shape::Batch),
            without(
                &["list", "prefetch", "first_page", "resume_at", "stream"],
                false
            )
        );
        assert_eq!(
            owed(Shape::Stream),
            without(
                &["list", "prefetch", "first_page", "resume_at", "batch"],
                false
            )
        );
    }

    #[test]
    fn an_export_of_a_surface_the_lane_does_not_execute_owes_no_idiom() {
        let owed = Contract::surfaced([
            ("a__get", Shape::Await, "run"),
            ("a__batch", Shape::Batch, "other"),
        ])
        .executing(["run"])
        .expect("a surface")
        .owed_idioms();
        assert_eq!(owed, without(&LIST_BATCH_STREAM_IDIOMS, false));
    }

    #[test]
    fn only_a_lane_of_the_host_interface_surface_alone_owes_its_idioms_alone() {
        let held = |surfaces: &[&str]| {
            beside_every_shape(("a__claim", Shape::Await, HOST_INTERFACE_SURFACE))
                .executing(surfaces.iter().copied())
                .expect("surfaces")
                .owed_idioms()
        };
        assert_eq!(
            held(&[HOST_INTERFACE_SURFACE]),
            census::HOST_INTERFACE_IDIOMS
        );
        assert_eq!(held(&[HOST_INTERFACE_SURFACE, "run"]), owed_idioms(false));
        assert_eq!(held(&["run"]), owed_idioms(false));
    }

    #[test]
    fn only_a_lane_of_the_client_constructor_surface_alone_owes_await_alone() {
        let held = |surfaces: &[&str]| {
            beside_every_shape(("a__enter", Shape::Await, CLIENT_CONSTRUCTOR_SURFACE))
                .executing(surfaces.iter().copied())
                .expect("surfaces")
                .owed_idioms()
        };
        assert_eq!(
            held(&[CLIENT_CONSTRUCTOR_SURFACE]),
            census::CLIENT_CONSTRUCTOR_IDIOMS
        );
        assert_eq!(
            held(&[CLIENT_CONSTRUCTOR_SURFACE, "run"]),
            owed_idioms(false)
        );
        assert_eq!(held(&["run"]), owed_idioms(false));
    }

    #[test]
    fn only_a_lane_of_the_peer_refusal_surface_alone_owes_await_alone() {
        let held = |surfaces: &[&str]| {
            beside_every_shape(("a__open_refused", Shape::Await, PEER_REFUSAL_SURFACE))
                .executing(surfaces.iter().copied())
                .expect("surfaces")
                .owed_idioms()
        };
        assert_eq!(held(&[PEER_REFUSAL_SURFACE]), ["await"]);
        assert_eq!(held(&[PEER_REFUSAL_SURFACE, "run"]), owed_idioms(false));
        assert_eq!(held(&["run"]), owed_idioms(false));
    }

    #[test]
    fn a_lane_of_a_surface_with_no_published_export_owes_await_alone() {
        let held = |surfaces: &[&str]| {
            beside_every_shape(("a__get", Shape::Await, "run"))
                .executing(surfaces.iter().copied())
                .expect("surfaces")
                .owed_idioms()
        };
        assert_eq!(held(&["seeded"]), ["await"]);
        assert_eq!(held(&["seeded", "run"]), owed_idioms(false));
        assert_eq!(
            held(&[CATALOG_SURFACE]),
            without(&LIST_BATCH_STREAM_IDIOMS, true)
        );
    }

    /// The core of a lane that executes the surface of the loading feature.
    fn catalog_core() -> Arc<Core> {
        Core::new(
            Contract::surfaced([("a__get", Shape::Await, "run")])
                .executing(["run", CATALOG_SURFACE])
                .expect("surfaces"),
        )
    }

    fn catalog_hello(says: bool, idioms: Vec<String>) -> pb::Hello {
        pb::Hello {
            lane: "typescript".to_owned(),
            exports: vec!["a__get".to_owned()],
            idioms,
            catalogs: says,
            ..pb::Hello::default()
        }
    }

    #[test]
    fn a_lane_is_owed_catalogs_when_it_executes_the_loading_surface() {
        assert!(catalog_core().contract().catalogs());
        let without = Contract::surfaced([("a__get", Shape::Await, "run")])
            .executing(["run"])
            .expect("a surface");
        assert!(!without.catalogs());
        assert!(!contract().catalogs());
    }

    #[test]
    fn a_lane_owed_catalogs_that_says_hello_without_them_ends_the_run_with_exit_code_two() {
        let core = catalog_core();
        core.greet(catalog_hello(
            false,
            owed_idioms(true).into_iter().map(str::to_owned).collect(),
        ));
        let why = core.ended().expect("ended");
        assert!(why.contains("catalogs"), "{why}");
        assert!(core.hello.borrow().is_none());
    }

    #[test]
    fn a_lane_not_owed_catalogs_that_advertises_them_is_accepted() {
        let core = Core::new(contract());
        core.greet(super::fixtures::catalog_advertising_hello());
        assert_eq!(core.ended(), None);
        assert!(core.hello.borrow().is_some());
    }

    #[test]
    fn a_lane_advertising_catalogs_without_their_idioms_ends_the_run() {
        let core = Core::new(contract());
        core.greet(pb::Hello {
            lane: "kotlin".to_owned(),
            exports: vec!["a__get".to_owned(), "a__list".to_owned()],
            idioms: IDIOMS.iter().map(|i| (*i).to_owned()).collect(),
            catalogs: true,
            ..pb::Hello::default()
        });
        let why = core.ended().expect("ended");
        assert!(
            why.contains("idioms") && why.contains("catalog.render"),
            "{why}"
        );
    }

    #[test]
    fn a_lane_owed_catalogs_must_carry_the_catalog_idioms() {
        let core = catalog_core();
        core.greet(catalog_hello(
            true,
            IDIOMS.iter().map(|i| (*i).to_owned()).collect(),
        ));
        let why = core.ended().expect("ended");
        assert!(
            why.contains("idioms") && why.contains("catalog.render"),
            "{why}"
        );
        let accepted = catalog_core();
        accepted.greet(catalog_hello(
            true,
            owed_idioms(true).into_iter().map(str::to_owned).collect(),
        ));
        assert_eq!(accepted.ended(), None);
        assert!(accepted.hello.borrow().is_some());
    }

    #[tokio::test]
    async fn a_hello_that_declares_other_idioms_ends_the_run() {
        let core = Core::new(contract());
        let reply = core
            .next(&hello("kotlin", &["a__get", "a__list"], &["await"]))
            .await
            .expect("finish");
        assert!(matches!(
            command(&reply).op,
            Some(pb::command::Op::Finish(_))
        ));
        assert!(core.ended().expect("ended").contains("idioms"));
    }

    #[tokio::test]
    async fn a_second_hello_changes_nothing() {
        let core = Core::new(contract());
        let waiting = {
            let core = Arc::clone(&core);
            tokio::spawn(async move { core.send(gc()).await })
        };
        let _ = core.next(&good_hello()).await;
        core.greet(pb::Hello {
            lane: "swift".to_owned(),
            ..pb::Hello::default()
        });
        assert_eq!(core.name(), "kotlin");
        waiting.abort();
    }

    #[tokio::test]
    async fn a_malformed_report_ends_the_run() {
        let core = Core::new(contract());
        let reply = core.next(&[0xff, 0xff]).await.expect("finish");
        assert!(matches!(
            command(&reply).op,
            Some(pb::command::Op::Finish(_))
        ));
        assert!(core.ended().expect("ended").contains("does not decode"));
    }

    #[tokio::test]
    async fn the_first_reason_to_end_the_run_stays() {
        let core = Core::new(contract());
        core.end(2, "first");
        core.end(3, "second");
        assert_eq!(core.ended(), Some("first"));
    }

    #[tokio::test]
    async fn a_command_the_foreign_side_never_answers_is_lost_after_the_timeout() {
        let core = Core::with_report_timeout(contract(), Duration::from_millis(20));
        let lost = core.send(gc()).await.expect_err("silent");
        let Lost::Silent(why) = lost else {
            panic!("not silent");
        };
        assert!(why.contains("sent no report for command 1"), "{why}");
        assert!(locked(&core.pending).is_empty());
    }

    #[tokio::test]
    async fn a_command_waiting_when_the_run_finishes_is_lost() {
        let core = Core::new(contract());
        let waiting = {
            let core = Arc::clone(&core);
            tokio::spawn(async move { core.send(gc()).await })
        };
        tokio::task::yield_now().await;
        while locked(&core.pending).is_empty() {
            tokio::task::yield_now().await;
        }
        core.finish(0);
        let lost = waiting.await.expect("joins").expect_err("lost");
        assert!(lost.to_string().contains("dropped"), "{lost}");
    }

    #[tokio::test]
    async fn a_withdrawn_command_ignores_its_late_report() {
        let core = Core::new(contract());
        let (id, report) = core.submit(gc()).expect("sent");
        core.withdraw(id);
        let late = answer(id, pb::report::Outcome::Unit(Box::default()));
        assert!(core.next(&late).await.is_none());
        assert!(matches!(
            core.await_report(id, report).await,
            Err(Lost::Ended(_))
        ));
    }

    #[test]
    fn no_command_is_submitted_once_the_run_finished() {
        let core = Core::new(contract());
        core.finish(0);
        assert!(matches!(core.submit(gc()), Err(Lost::Ended(_))));
    }

    #[tokio::test]
    async fn a_report_nobody_waits_for_is_ignored() {
        let core = Core::new(contract());
        assert_eq!(
            core.next(&answer(99, pb::report::Outcome::Unit(Box::default())))
                .await,
            None
        );
    }

    #[tokio::test]
    async fn a_host_is_forgotten_with_the_last_id_that_keeps_it() {
        let core = Core::new(contract());
        let host = core.register_host(LaneHost::detached(core.name_cell()));
        core.hold(7, host);
        core.hold(8, host);
        core.hold_as(9, &[7, 8]);
        core.hold_as(0, &[7]);
        core.hold_as(10, &[99]);
        core.let_go(7);
        core.let_go(10);
        core.forget_handle(8);
        assert!(core.host(host).is_some(), "id 9 keeps it");
        core.let_go(9);
        assert!(core.host(host).is_none());
    }

    #[tokio::test]
    async fn hosts_and_handle_shapes_are_remembered_until_forgotten() {
        let core = Core::new(contract());
        let host = LaneHost::detached(core.name_cell());
        let id = core.register_host(Arc::clone(&host));
        assert_eq!(id, 1);
        assert!(core.host(id).is_some());
        assert!(core.host(2).is_none());
        core.note_handle(5, Shape::Stream);
        assert_eq!(core.handle_shape(5), Some(Shape::Stream));
        core.forget_handle(5);
        assert_eq!(core.handle_shape(5), None);
    }
}

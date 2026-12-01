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

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};

use crate::census::{self, IDIOMS, Provenance};
use crate::host::LaneHost;
use crate::wire::{self, pb};

/// How long a command waits for its report before the lane gives up on it.
pub const REPORT_TIMEOUT: Duration = Duration::from_secs(120);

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
    /// The idiom of [`IDIOMS`] a call of this shape exercises.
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

/// The exports a lane must dispatch, each with the shape of what it returns:
/// the content of `l2-methods.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contract {
    exports: Vec<(String, Shape)>,
}

impl Contract {
    /// A contract of `exports`.
    #[must_use]
    pub fn new<S: Into<String>>(exports: impl IntoIterator<Item = (S, Shape)>) -> Self {
        Self {
            exports: exports
                .into_iter()
                .map(|(export, shape)| (export.into(), shape))
                .collect(),
        }
    }

    /// The shape of `export`; none when the contract does not declare it.
    #[must_use]
    pub fn shape(&self, export: &str) -> Option<Shape> {
        self.exports
            .iter()
            .find(|(name, _)| name == export)
            .map(|(_, shape)| *shape)
    }

    /// The names of the exports, in declaration order.
    #[must_use]
    pub fn exports(&self) -> Vec<&str> {
        self.exports.iter().map(|(name, _)| name.as_str()).collect()
    }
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
    hosts: Mutex<HashMap<u64, Arc<LaneHost>>>,
    host_ids: AtomicU64,
    shapes: Mutex<HashMap<u64, Shape>>,
    sender: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    commands: AsyncMutex<mpsc::UnboundedReceiver<Vec<u8>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<pb::Report>>>,
    hello: watch::Sender<Option<Arc<pb::Hello>>>,
    name: Arc<OnceLock<&'static str>>,
    ended: OnceLock<String>,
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
            host_ids: AtomicU64::new(1),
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
        locked(&self.hosts).insert(id, host);
        id
    }

    /// The host registered under `id`.
    #[must_use]
    pub fn host(&self, id: u64) -> Option<Arc<LaneHost>> {
        locked(&self.hosts).get(&id).cloned()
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
        locked(&self.shapes).remove(&handle);
    }

    /// Sends `op` to the foreign side and waits for its report.
    ///
    /// # Errors
    /// [`Lost`] when the run ended, or the foreign side did not answer within
    /// the timeout.
    pub async fn send(&self, op: pb::command::Op) -> Result<pb::Report, Lost> {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        let (settle, report) = oneshot::channel();
        locked(&self.pending).insert(id, settle);
        let sent = locked(&self.sender)
            .as_ref()
            .is_some_and(|sender| sender.send(wire::encode_command(id, op)).is_ok());
        if !sent {
            locked(&self.pending).remove(&id);
            return Err(Lost::Ended(
                self.ended()
                    .unwrap_or("the run is over: no command can be sent")
                    .to_owned(),
            ));
        }
        match tokio::time::timeout(self.timeout, report).await {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(_)) => Err(Lost::Ended(
                self.ended()
                    .unwrap_or("the report of the command was dropped")
                    .to_owned(),
            )),
            Err(_) => {
                locked(&self.pending).remove(&id);
                Err(Lost::Silent(format!(
                    "the foreign lane {} sent no report for command {id} within {:?}",
                    self.name(),
                    self.timeout
                )))
            }
        }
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
        let wanted: BTreeSet<&str> = self.contract.exports().into_iter().collect();
        if declared != wanted {
            let missing: Vec<_> = wanted.difference(&declared).copied().collect();
            let extra: Vec<_> = declared.difference(&wanted).copied().collect();
            self.end(
                2,
                &format!(
                    "the dispatch of lane {} is stale: it lacks the exports {missing:?} and carries {extra:?} the contract does not declare",
                    hello.lane
                ),
            );
            return;
        }
        let idioms: BTreeSet<&str> = hello.idioms.iter().map(String::as_str).collect();
        let owed: BTreeSet<&str> = IDIOMS.into_iter().collect();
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
    fn a_lane_is_named_for_the_foreign_side_or_foreign() {
        assert_eq!(
            ["ffi", "kotlin", "swift", "go", "cobol"].map(lane_name),
            ["ffi", "kotlin", "swift", "go", "foreign"]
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
    async fn a_report_nobody_waits_for_is_ignored() {
        let core = Core::new(contract());
        assert_eq!(
            core.next(&answer(99, pb::report::Outcome::Unit(Box::default())))
                .await,
            None
        );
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

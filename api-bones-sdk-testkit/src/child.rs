// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A foreign dispatcher that runs as a child process of the test binary.
//!
//! The test binary stays the parent: it owns the steps, the fixture, the
//! credentials and the census. [`run`] binds a unix socket, spawns the child
//! with the socket's path in [`SOCKET_ENV`] and speaks `ChildFrame`s with it:
//! the child's reports go to the pump of the harness, the pump's commands go
//! to the child, and the child's calls into its host are answered from the
//! host of the client they name, off the pump.
//!
//! Any breach of the protocol ends the run red: the parent kills its own
//! child handle, ends the pump and returns a non-zero code. Nothing is retried
//! and nothing falls back to another lane.

use std::collections::HashSet;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use api_bones_sdk::lane::{self, ClientIdentityPem, HostReply, Zeroizing};
use api_bones_sdk_ffi::{FfiError, FfiHost as _};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixListener;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, ChildStderr};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::census::{self, Subject};
use crate::harness::LaneHarness;
use crate::host::{Kept, LaneHost};
use crate::program::sha256_hex;
use crate::pump::Core;
use crate::step;
use crate::wire::{self, pb};

/// The environment variable that names the socket the child connects to.
pub const SOCKET_ENV: &str = "BREFWIZ_LANE_SOCKET";

/// How long the child has to connect to the socket.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the child has to exit once it closed its socket after `Finish`.
pub const EXIT_TIMEOUT: Duration = Duration::from_secs(30);

/// How much of the child's stderr a failure quotes.
const STDERR_TAIL: usize = 4096;

/// The flag that lets the child collect garbage on command.
const EXPOSE_GC: &str = "--expose-gc";

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs the child `node` as the foreign side of `harness` and returns the exit
/// code of the run: the child's exit status, which must be the code of the
/// `Finish` the pump sent. Anything else is red (2).
///
/// The child is started as `node` with `--expose-gc` ahead of its arguments.
/// The last argument of `node` is the dispatch file: its sha256 must be the
/// one the child's `Hello` reports.
pub async fn run(harness: &LaneHarness, node: Command) -> i32 {
    start(&harness.core(), &node, CONNECT_TIMEOUT, EXIT_TIMEOUT).await
}

async fn start(core: &Arc<Core>, node: &Command, connect: Duration, exit: Duration) -> i32 {
    let launched = match prepare(node) {
        Ok((command, sha)) => launch(core, command, &sha, connect, exit).await,
        Err(why) => Err(why),
    };
    conclude(core, launched)
}

/// The code of the run; a run that ended red ends the pump too, so no step
/// waits for a child that is gone.
fn conclude(core: &Arc<Core>, result: Result<i32, String>) -> i32 {
    match result {
        Ok(exit) => exit,
        Err(why) => {
            eprintln!("the lane child ended the run red: {why}");
            core.end(2, &why);
            2
        }
    }
}

/// What the child is spawned as, and the sha256 its `Hello` must report.
fn prepare(node: &Command) -> Result<(Command, String), String> {
    Ok((with_gc(node), dispatch_sha(node)?))
}

/// The sha256 of the dispatch file, the last argument of `node`.
fn dispatch_sha(node: &Command) -> Result<String, String> {
    let file = node
        .get_args()
        .last()
        .ok_or("the node command names no dispatch file")?;
    std::fs::read(file)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|error| format!("the dispatch file {file:?} cannot be read: {error}"))
}

/// `node` with `--expose-gc` ahead of its arguments, unless it has it.
fn with_gc(node: &Command) -> Command {
    let mut command = Command::new(node.get_program());
    if !node.get_args().any(|arg| arg == EXPOSE_GC) {
        command.arg(EXPOSE_GC);
    }
    command.args(node.get_args());
    for (name, value) in node.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    if let Some(directory) = node.get_current_dir() {
        command.current_dir(directory);
    }
    command
}

async fn launch(
    core: &Arc<Core>,
    mut command: Command,
    sha: &str,
    connect: Duration,
    exit: Duration,
) -> Result<i32, String> {
    let socket = Socket::bind().map_err(|error| format!("the socket cannot be bound: {error}"))?;
    command
        .env(SOCKET_ENV, &socket.path)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("the child cannot be spawned: {error}"))?;
    let mut tail = Tail::capture(child.stderr.take());
    let driven = drive(core, &socket, &mut child, sha, (connect, exit), &mut tail).await;
    if driven.is_err() {
        // Only this run's own handle is ever killed.
        let _ = child.kill().await;
    }
    driven
}

/// The directory and socket of one run; the directory goes with it.
struct Socket {
    directory: PathBuf,
    path: PathBuf,
    listener: UnixListener,
}

impl Socket {
    /// A socket `0600` in a fresh directory `0700` under `$TMPDIR`.
    fn bind() -> std::io::Result<Self> {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        let directory = std::env::temp_dir().join(format!(
            "lane-{}-{}-{nanos}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path = directory.join("s");
        let bound = UnixListener::bind(&path).and_then(|listener| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(listener)
        });
        match bound {
            Ok(listener) => Ok(Self {
                directory,
                path,
                listener,
            }),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&directory);
                Err(error)
            }
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// The last bytes of the child's stderr, which are also forwarded to the parent's stderr.
struct Tail {
    kept: Arc<Mutex<Vec<u8>>>,
    task: Option<JoinHandle<()>>,
}

impl Tail {
    fn capture(stderr: Option<ChildStderr>) -> Self {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let task = stderr.map(|mut stderr| {
            let kept = Arc::clone(&kept);
            tokio::spawn(async move {
                let mut chunk = [0_u8; 4096];
                while let Ok(read) = stderr.read(&mut chunk).await {
                    if read == 0 {
                        break;
                    }
                    let _ = std::io::stderr().write_all(&chunk[..read]);
                    let mut kept = locked(&kept);
                    kept.extend_from_slice(&chunk[..read]);
                    let excess = kept.len().saturating_sub(STDERR_TAIL);
                    kept.drain(..excess);
                }
            })
        });
        Self { kept, task }
    }

    /// What the child wrote last, once its stderr closed.
    async fn text(&mut self) -> String {
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        }
        String::from_utf8_lossy(&locked(&self.kept)).into_owned()
    }
}

/// What the reader and the host calls tell the loop of a run.
enum Event {
    Frame(pb::ChildFrame),
    Broken(String),
    Closed,
}

/// The commands the child owes a report for, and the code of the `Finish` once
/// it was sent.
#[derive(Default)]
struct Ledger {
    owed: Mutex<HashSet<u64>>,
    finish: Mutex<Option<i32>>,
}

impl Ledger {
    fn finish(&self) -> Option<i32> {
        *locked(&self.finish)
    }
}

async fn read_frames(mut half: OwnedReadHalf, events: UnboundedSender<Event>) {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        loop {
            match wire::split_frame(&buffer) {
                Ok(Some((frame, used))) => {
                    buffer.drain(..used);
                    let _ = events.send(Event::Frame(frame));
                }
                Ok(None) => break,
                Err(malformed) => {
                    let _ = events.send(Event::Broken(malformed.0));
                    return;
                }
            }
        }
        match half.read(&mut chunk).await {
            Ok(0) => {
                let _ = events.send(Event::Closed);
                return;
            }
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error) => {
                let _ = events.send(Event::Broken(format!("the socket cannot be read: {error}")));
                return;
            }
        }
    }
}

/// Writes the frames of the parent until they end or `stop` fires, then
/// shuts the write half so the child sees the end of the stream.
async fn write_frames(
    mut half: OwnedWriteHalf,
    mut frames: UnboundedReceiver<Zeroizing<Vec<u8>>>,
    events: UnboundedSender<Event>,
    mut stop: oneshot::Receiver<()>,
) {
    loop {
        let frame = tokio::select! {
            frame = frames.recv() => frame,
            _ = &mut stop => None,
        };
        let Some(frame) = frame else { break };
        if let Err(error) = half.write_all(&frame).await {
            let _ = events.send(Event::Broken(format!(
                "the socket cannot be written: {error}"
            )));
            return;
        }
    }
    let _ = half.shutdown().await;
}

/// Resolves at `at`, never when there is none.
async fn wait_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Writes each command the pump hands out to the child, remembering the ones
/// owed a report and the `Finish`. `first` is the child's `hello`.
async fn pump(
    core: Arc<Core>,
    first: Vec<u8>,
    frames: UnboundedSender<Zeroizing<Vec<u8>>>,
    ledger: Arc<Ledger>,
) {
    let pull = wire::encode_report(&pb::Report {
        outcome: Some(pb::report::Outcome::Pull(Box::default())),
        ..pb::Report::default()
    });
    let mut next = core.next(&first).await;
    while let Some(bytes) = next {
        if let Ok(command) = wire::decode_command(&bytes) {
            if let Some(pb::command::Op::Finish(finish)) = &command.op {
                *locked(&ledger.finish) = Some(finish.exit_code);
            } else {
                locked(&ledger.owed).insert(command.id);
            }
        }
        if frames
            .send(Zeroizing::new(wire::command_frame(&bytes)))
            .is_err()
        {
            return;
        }
        next = core.next(&pull).await;
    }
}

/// The wire form of what a client presents.
fn identity_of(stated: ClientIdentityPem) -> pb::ClientIdentity {
    pb::ClientIdentity {
        chain_pem: stated.chain_pem,
        key_pem: stated.key_pem.as_bytes().to_vec(),
        trust_pem: stated.trust_pem,
        peer_spiffe_ids: stated.peer_spiffe_ids,
        ..pb::ClientIdentity::default()
    }
}

/// The answer that carries the failure of a host call.
fn failed(error: FfiError) -> pb::host_answer::Answer {
    let FfiError::Call { bytes } = error;
    pb::host_answer::Answer::Error(Box::new(wire::decode_failure(&bytes).unwrap_or_default()))
}

/// What a host call is answered with, short of the id it answers.
struct Served {
    answer: pb::host_answer::Answer,
    /// `HostAnswer.declared_peers`.
    declared_peers: Option<Vec<u8>>,
}

impl From<pb::host_answer::Answer> for Served {
    fn from(answer: pb::host_answer::Answer) -> Self {
        Self {
            answer,
            declared_peers: None,
        }
    }
}

/// The answer of `host` to `ask`.
fn serve(host: &LaneHost, ask: pb::host_call::Ask) -> Served {
    use pb::host_answer::Answer;
    use pb::host_call::Ask;
    let answer = match ask {
        Ask::Credential(ask) => match host.credential_with_peers(ask.refresh) {
            Ok((answer, peers)) => {
                return Served {
                    answer: Answer::Credential(answer),
                    declared_peers: Some(peers),
                };
            }
            Err(error) => failed(error),
        },
        Ask::CredentialPeers(_) => Answer::CredentialPeers(host.credential_peers()),
        Ask::ClientIdentity(_) => match host.client_identity() {
            None => Answer::Done(Box::default()),
            Some(Ok(stated)) => Answer::ClientIdentity(Box::new(identity_of(stated))),
            Some(Err(error)) => failed(error),
        },
        Ask::JarLoad(_) => host
            .jar_load()
            .map_or_else(|| Answer::Done(Box::default()), Answer::JarState),
        Ask::JarStore(state) => match host.jar_store(&state) {
            Ok(()) => Answer::Done(Box::default()),
            Err(error) => failed(error),
        },
        Ask::Anonymous(_) => Answer::Anonymous(host.anonymous()),
        Ask::Unauthenticated(_) => {
            host.unauthenticated();
            Answer::Done(Box::default())
        }
        Ask::SpanStart(start) => Answer::SpanStarted(host.span_start(start)),
        Ask::SpanEnd(end) => {
            host.span_end(end);
            Answer::Done(Box::default())
        }
        Ask::InterfaceCall(_) => failed(FfiError::from(api_bones_sdk::Error::internal(
            "a client's host is no host interface",
        ))),
    };
    answer.into()
}

/// The answer to `ask` of a host that was forgotten: what a call abandoned by
/// its caller may still ask after the last id keeping its host is gone.
///
/// The peers of such a host are undecodable bytes, the set a throwing
/// credential source yields, which a pinned call refuses. Empty bytes would
/// say the source declares no set.
fn serve_forgotten(ask: &pb::host_call::Ask) -> pb::host_answer::Answer {
    use pb::host_answer::Answer;
    use pb::host_call::Ask;
    match ask {
        Ask::SpanStart(_) => Answer::SpanStarted(Vec::new()),
        Ask::Anonymous(_) => Answer::Anonymous(true),
        Ask::Credential(_) => failed(FfiError::from(lane::host_ended())),
        Ask::CredentialPeers(_) => Answer::CredentialPeers(vec![0xff]),
        _ => Answer::Done(Box::default()),
    }
}

/// The answer of the host interface `kept` to `call`.
async fn serve_interface(kept: Kept, call: pb::InterfaceCall) -> pb::host_answer::Answer {
    use pb::host_answer::Answer;
    let reply = match kept {
        Kept::Live(slot) => slot.ask(&call.method, call.args).await,
        Kept::Ended => Err(lane::host_ended()),
    };
    match reply {
        Ok(HostReply::Held(held)) => Answer::Held(held),
        Ok(HostReply::Unavailable) => Answer::Unavailable(Box::default()),
        Ok(HostReply::Bytes(bytes)) => Answer::Bytes(bytes),
        Err(error) => failed(FfiError::from(error)),
    }
}

/// The delimited frame that answers `call` with `served`. The frame and the
/// private key it may carry are wiped when dropped.
fn answer_frame(call: u64, served: impl Into<Served>) -> Zeroizing<Vec<u8>> {
    let Served {
        answer,
        declared_peers,
    } = served.into();
    let mut frame = pb::ChildFrame {
        frame: Some(pb::child_frame::Frame::HostAnswer(Box::new(
            pb::HostAnswer {
                call,
                answer: Some(answer),
                declared_peers,
                ..pb::HostAnswer::default()
            },
        ))),
        ..pb::ChildFrame::default()
    };
    let bytes = Zeroizing::new(wire::encode_frame(&frame));
    if let Some(pb::child_frame::Frame::HostAnswer(answered)) = &mut frame.frame
        && let Some(pb::host_answer::Answer::ClientIdentity(identity)) = &mut answered.answer
    {
        drop(Zeroizing::new(std::mem::take(&mut identity.key_pem)));
    }
    bytes
}

/// The state of one run's loop.
struct Session {
    core: Arc<Core>,
    sha: String,
    ledger: Arc<Ledger>,
    frames: UnboundedSender<Zeroizing<Vec<u8>>>,
    events: UnboundedSender<Event>,
    calls: HashSet<u64>,
    pump: Option<JoinHandle<()>>,
}

impl Session {
    async fn frame(&mut self, frame: pb::ChildFrame) -> Result<(), String> {
        use pb::child_frame::Frame;
        match frame.frame {
            Some(Frame::Report(report)) => self.report(*report).await,
            Some(Frame::HostCall(call)) => self.host_call(*call),
            Some(Frame::Command(_)) => {
                Err("the child sent a command: only the parent sends commands".to_owned())
            }
            Some(Frame::HostAnswer(_)) => {
                Err("the child sent a host answer: only the parent answers host calls".to_owned())
            }
            None => Err("a frame of the child carries no message".to_owned()),
        }
    }

    async fn report(&mut self, report: pb::Report) -> Result<(), String> {
        use pb::report::Outcome;
        if report.id == 0
            && let Some(Outcome::Crash(crash)) = &report.outcome
        {
            return Err(format!(
                "the child crashed: {}\n{}",
                crash.message, crash.stack
            ));
        }
        if self.pump.is_some() {
            return self.result(report).await;
        }
        let Some(Outcome::Hello(hello)) = &report.outcome else {
            return Err("the first frame of the child is not its hello".to_owned());
        };
        if hello.dispatch_sha256 != self.sha {
            return Err(format!(
                "the dispatch file the child reports (sha256 {}) is not the one launched (sha256 {})",
                hello.dispatch_sha256, self.sha
            ));
        }
        let task = tokio::spawn(pump(
            Arc::clone(&self.core),
            wire::encode_report(&report),
            self.frames.clone(),
            Arc::clone(&self.ledger),
        ));
        self.pump = Some(task);
        Ok(())
    }

    /// The report of a command the child owes an answer for.
    async fn result(&self, report: pb::Report) -> Result<(), String> {
        use pb::report::Outcome;
        match &report.outcome {
            Some(Outcome::Hello(_)) => return Err("the child said hello twice".to_owned()),
            Some(Outcome::Pull(_)) => {
                return Err("a pull never crosses the socket".to_owned());
            }
            _ if report.id == 0 => {
                return Err("a report of id 0 that is no hello".to_owned());
            }
            _ => {}
        }
        if !locked(&self.ledger.owed).remove(&report.id) {
            return Err(format!(
                "the child reported command {}, which is not one it owes",
                report.id
            ));
        }
        self.core.next(&wire::encode_report(&report)).await;
        Ok(())
    }

    /// Answers the call of the child's host on a blocking thread, apart from
    /// the pump: the answer is computed in Rust alone.
    fn host_call(&mut self, call: pb::HostCall) -> Result<(), String> {
        if call.call == 0 || !self.calls.insert(call.call) {
            return Err(format!(
                "host call {} is not a fresh call id above zero",
                call.call
            ));
        }
        if let Some(pb::host_call::Ask::InterfaceCall(asked)) = &call.ask {
            let kept = self.core.interfaces().get(call.host).ok_or_else(|| {
                format!(
                    "host call {} names host interface {}, which no call registered",
                    call.call, call.host
                )
            })?;
            if let Kept::Live(slot) = &kept {
                let idiom = interface_idiom(slot.is_retained());
                census::record(&step::current(), self.core.name(), Subject::Idiom(idiom)).report();
            }
            let asked = pb::InterfaceCall::clone(asked);
            let runtime = tokio::runtime::Handle::current();
            self.answer(call.call, move || {
                runtime.block_on(serve_interface(kept, asked))
            });
            return Ok(());
        }
        let host = self.core.host(call.host);
        if host.is_none() && !self.core.forgot_host(call.host) {
            return Err(format!(
                "host call {} names host {}, which no open registered",
                call.call, call.host
            ));
        }
        let ask = call
            .ask
            .ok_or_else(|| format!("host call {} asks nothing", call.call))?;
        self.answer(call.call, move || match host {
            Some(host) => serve(&host, ask),
            None => serve_forgotten(&ask).into(),
        });
        Ok(())
    }

    /// Sends what `serve` answers to the host call `id`.
    fn answer<A>(&self, id: u64, serve: impl FnOnce() -> A + Send + 'static)
    where
        A: Into<Served> + Send + 'static,
    {
        let (frames, events) = (self.frames.clone(), self.events.clone());
        tokio::spawn(async move {
            match tokio::task::spawn_blocking(serve).await {
                Ok(answer) => {
                    let _ = frames.send(answer_frame(id, answer));
                }
                Err(error) => {
                    let _ = events.send(Event::Broken(format!("host call {id} panicked: {error}")));
                }
            }
        });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}

/// `status` and the stderr of a child that left the run early.
async fn left(status: std::io::Result<ExitStatus>, tail: &mut Tail, when: &str) -> String {
    let status = status.map_or_else(
        |error| format!("unknown ({error})"),
        |status| status.to_string(),
    );
    format!(
        "the child exited ({status}) {when}; its stderr ends:\n{}",
        tail.text().await
    )
}

/// Serves one child over `socket` until it exits; the code it exited with when
/// that is the code of the `Finish` the pump sent. `waits` is how long the
/// child has to connect and how long it has to exit once it closed its
/// socket after `Finish`.
///
/// A child that ended its side of the socket after `Finish` may wait for the
/// parent's side to close before it exits, so the parent closes its write half
/// at once; a child that still does not exit in time is killed and the run is red.
async fn drive(
    core: &Arc<Core>,
    socket: &Socket,
    child: &mut Child,
    sha: &str,
    waits: (Duration, Duration),
    tail: &mut Tail,
) -> Result<i32, String> {
    let (connect, exit) = waits;
    let stream = tokio::select! {
        accepted = tokio::time::timeout(connect, socket.listener.accept()) => match accepted {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(error)) => return Err(format!("the socket does not accept: {error}")),
            Err(_) => return Err(format!("the child did not connect within {connect:?}")),
        },
        status = child.wait() => return Err(left(status, tail, "before it connected").await),
    };
    let (read, write) = stream.into_split();
    let (events, mut incoming) = unbounded_channel();
    let (frames, outgoing) = unbounded_channel();
    tokio::spawn(read_frames(read, events.clone()));
    let (close, stop) = oneshot::channel();
    tokio::spawn(write_frames(write, outgoing, events.clone(), stop));
    let ledger = Arc::new(Ledger::default());
    let mut session = Session {
        core: Arc::clone(core),
        sha: sha.to_owned(),
        ledger: Arc::clone(&ledger),
        frames,
        events,
        calls: HashSet::new(),
        pump: None,
    };
    let mut reading = true;
    let mut close = Some(close);
    let mut exit_by = None;
    loop {
        tokio::select! {
            event = incoming.recv(), if reading => match event {
                Some(Event::Frame(frame)) => session.frame(frame).await?,
                Some(Event::Broken(why)) => return Err(why),
                Some(Event::Closed) | None => {
                    if ledger.finish().is_none() {
                        return Err("the child closed its socket before Finish".to_owned());
                    }
                    reading = false;
                    if let Some(close) = close.take() {
                        let _ = close.send(());
                    }
                    exit_by = Some(Instant::now() + exit);
                }
            },
            () = wait_until(exit_by) => {
                let _ = child.kill().await;
                return Err(format!(
                    "the child did not exit within {exit:?} of closing its socket after Finish; its stderr ends:\n{}",
                    tail.text().await
                ));
            }
            _ = socket.listener.accept() => {
                return Err("a second connection to the socket of the run".to_owned());
            }
            status = child.wait() => {
                let Some(expected) = ledger.finish() else {
                    return Err(left(status, tail, "before Finish").await);
                };
                let exit = status.ok().and_then(|status| status.code());
                return if exit == Some(expected) {
                    Ok(expected)
                } else {
                    Err(format!(
                        "the child exited with {exit:?}, not the {expected} the Finish named; its stderr ends:\n{}",
                        tail.text().await
                    ))
                };
            }
        }
    }
}

/// The idiom the census counts for asking a host interface, by whether the SDK
/// retains it after its call.
fn interface_idiom(retained: bool) -> &'static str {
    if retained {
        census::RETAINED_INTERFACE
    } else {
        census::BORROWED_INTERFACE
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use api_bones_batch::{
        Credential, CredentialAsk, CredentialFuture, CredentialSource, Identity,
    };
    use api_bones_sdk::lane::{HostParts, HostSlot};
    use buffa::Message as _;
    use tokio::net::UnixStream;

    use super::*;
    use crate::census::IDIOMS;
    use crate::pump::fixtures::{contract, gc, hello};

    #[test]
    fn asking_an_interface_counts_the_idiom_of_its_lifetime() {
        assert_eq!(interface_idiom(false), census::BORROWED_INTERFACE);
        assert_eq!(interface_idiom(true), census::RETAINED_INTERFACE);
    }

    /// The sha256 the fixture hello reports.
    const SHA: &str = "abc";

    /// A child that records its socket, waits for `go` and exits with `$CODE`.
    const WAITS: &str = r#"printf %s "$BREFWIZ_LANE_SOCKET" > "$OUT"; while [ ! -e "$GO" ]; do sleep 0.02; done; exit $CODE"#;

    fn scratch() -> PathBuf {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "child-test-{}-{}",
            std::process::id(),
            RUNS.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&directory).expect("a scratch directory");
        directory
    }

    /// One run of `launch` over a shell child, and the core it pumps.
    struct Rig {
        core: Arc<Core>,
        directory: PathBuf,
        run: JoinHandle<Result<i32, String>>,
    }

    impl Rig {
        fn start(script: &str, exit: i32, sha: &'static str, connect: Duration) -> Self {
            Self::start_with(script, exit, sha, (connect, Duration::from_secs(20)))
        }

        fn start_with(
            script: &str,
            exit: i32,
            sha: &'static str,
            waits: (Duration, Duration),
        ) -> Self {
            let directory = scratch();
            let core = Core::new(contract());
            let mut command = Command::new("sh");
            command
                .args(["-c", script])
                .env("OUT", directory.join("socket"))
                .env("GO", directory.join("go"))
                .env("CODE", exit.to_string());
            let run = tokio::spawn({
                let core = Arc::clone(&core);
                async move { launch(&core, command, sha, waits.0, waits.1).await }
            });
            Self {
                core,
                directory,
                run,
            }
        }

        fn waiting() -> Self {
            Self::start(WAITS, 0, SHA, Duration::from_secs(20))
        }

        /// The child connected to the socket it was given.
        async fn peer(&self) -> Peer {
            for _ in 0..500 {
                let path =
                    std::fs::read_to_string(self.directory.join("socket")).unwrap_or_default();
                if !path.is_empty()
                    && let Ok(stream) = UnixStream::connect(&path).await
                {
                    return Peer {
                        stream,
                        buffer: Vec::new(),
                    };
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("the child never wrote its socket");
        }

        /// The child's end after a clean hello and a finish: it received the
        /// parent's command and ended its own side of the socket.
        async fn peer_that_finished_and_closed(&mut self) -> Peer {
            let mut peer = self.peer().await;
            peer.send(&good_hello()).await;
            self.core.finish(0);
            let Some(pb::child_frame::Frame::Command(_)) = peer.read().await.frame else {
                panic!("the parent did not send a command");
            };
            peer.stream.shutdown().await.expect("ends its side");
            peer
        }

        /// Lets the child exit.
        fn release(&self) {
            std::fs::write(self.directory.join("go"), "").expect("the go file");
        }

        async fn result(&mut self) -> Result<i32, String> {
            tokio::time::timeout(Duration::from_secs(20), &mut self.run)
                .await
                .expect("the run ends")
                .expect("the run joins")
        }

        /// Ends the run with `code` and lets the child exit.
        async fn finish(&mut self, peer: &mut Peer, code: i32) -> Result<i32, String> {
            self.core.finish(code);
            let Some(pb::child_frame::Frame::Command(command)) = peer.read().await.frame else {
                panic!("the parent did not send a command");
            };
            let Some(pb::command::Op::Finish(finish)) = command.op else {
                panic!("the parent did not send a finish: {command:?}");
            };
            assert_eq!(finish.exit_code, code);
            self.release();
            self.result().await
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.release();
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    /// The child's end of the socket.
    struct Peer {
        stream: UnixStream,
        buffer: Vec<u8>,
    }

    impl Peer {
        async fn send(&mut self, frame: &pb::ChildFrame) {
            self.send_bytes(&wire::encode_frame(frame)).await;
        }

        async fn send_bytes(&mut self, bytes: &[u8]) {
            self.stream.write_all(bytes).await.expect("written");
        }

        async fn read(&mut self) -> pb::ChildFrame {
            loop {
                if let Some((frame, used)) = wire::split_frame(&self.buffer).expect("a frame") {
                    self.buffer.drain(..used);
                    return frame;
                }
                let mut chunk = [0_u8; 4096];
                let read = self.stream.read(&mut chunk).await.expect("reads");
                assert!(read > 0, "the parent closed the socket");
                self.buffer.extend_from_slice(&chunk[..read]);
            }
        }
    }

    fn framed(frame: pb::child_frame::Frame) -> pb::ChildFrame {
        pb::ChildFrame {
            frame: Some(frame),
            ..pb::ChildFrame::default()
        }
    }

    fn reported(id: u64, outcome: pb::report::Outcome) -> pb::ChildFrame {
        framed(pb::child_frame::Frame::Report(Box::new(pb::Report {
            id,
            outcome: Some(outcome),
            ..pb::Report::default()
        })))
    }

    fn hello_of(exports: &[&str], idioms: &[&str]) -> pb::ChildFrame {
        let report = wire::decode_report(&hello("typescript", exports, idioms)).expect("a report");
        framed(pb::child_frame::Frame::Report(Box::new(report)))
    }

    fn good_hello() -> pb::ChildFrame {
        hello_of(&["a__get", "a__list"], &IDIOMS)
    }

    fn asked(call: u64, host: u64, ask: pb::host_call::Ask) -> pb::ChildFrame {
        framed(pb::child_frame::Frame::HostCall(Box::new(pb::HostCall {
            call,
            host,
            ask: Some(ask),
            ..pb::HostCall::default()
        })))
    }

    /// Why the run ended red after the child sent `bytes`.
    async fn red_bytes(bytes: &[u8]) -> String {
        let mut rig = Rig::waiting();
        let mut peer = rig.peer().await;
        peer.send_bytes(bytes).await;
        rig.result().await.expect_err("the run is red")
    }

    /// Why the run ended red after the child sent `frames`.
    async fn red(frames: Vec<pb::ChildFrame>) -> String {
        red_bytes(
            &frames
                .iter()
                .flat_map(wire::encode_frame)
                .collect::<Vec<_>>(),
        )
        .await
    }

    #[tokio::test]
    async fn the_socket_is_private_and_goes_with_its_run() {
        use std::os::unix::fs::MetadataExt as _;
        let socket = Socket::bind().expect("binds");
        let (directory, path) = (socket.directory.clone(), socket.path.clone());
        let mode = |path: &Path| std::fs::metadata(path).expect("exists").mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&path), 0o600);
        assert!(directory.starts_with(std::env::temp_dir()));
        drop(socket);
        assert!(!directory.exists());
    }

    #[tokio::test]
    async fn a_child_that_never_connects_is_red_after_the_timeout() {
        let mut rig = Rig::start(WAITS, 0, SHA, Duration::from_millis(100));
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("did not connect within"), "{why}");
    }

    #[tokio::test]
    async fn a_child_that_exits_before_connecting_is_red_with_its_stderr() {
        let mut rig = Rig::start("echo gone >&2; exit 3", 0, SHA, Duration::from_secs(20));
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("before it connected"), "{why}");
        assert!(why.contains("gone"), "{why}");
    }

    #[tokio::test]
    async fn a_second_connection_is_red() {
        let mut rig = Rig::waiting();
        let _first = rig.peer().await;
        let _second = rig.peer().await;
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("second connection"), "{why}");
    }

    #[tokio::test]
    async fn a_frame_the_parent_cannot_accept_is_red_and_says_why() {
        let crash = || {
            reported(
                0,
                pb::report::Outcome::Crash(Box::new(pb::Crash {
                    message: "gc is not exposed".to_owned(),
                    stack: "at main".to_owned(),
                    ..pb::Crash::default()
                })),
            )
        };
        let anonymous = || pb::host_call::Ask::Anonymous(Box::default());
        let command = framed(pb::child_frame::Frame::Command(Box::default()));
        let answer = framed(pb::child_frame::Frame::HostAnswer(Box::default()));
        let kept = |id| reported(id, pb::report::Outcome::Kept(1));
        let pull = reported(0, pb::report::Outcome::Pull(Box::default()));
        let nobody = reported(99, pb::report::Outcome::Unit(Box::default()));
        let interface = pb::host_call::Ask::InterfaceCall(Box::default());
        let cases = [
            (
                vec![good_hello(), asked(1, 77, interface)],
                "names host interface 77, which no call registered",
            ),
            (vec![command], "only the parent sends commands"),
            (vec![answer], "only the parent answers"),
            (vec![pb::ChildFrame::default()], "carries no message"),
            (vec![kept(3)], "not its hello"),
            (vec![good_hello(), good_hello()], "hello twice"),
            (vec![good_hello(), pull], "never crosses the socket"),
            (vec![good_hello(), kept(0)], "id 0"),
            (
                vec![crash()],
                "the child crashed: gc is not exposed\nat main",
            ),
            (vec![good_hello(), crash()], "gc is not exposed"),
            (vec![good_hello(), nobody], "not one it owes"),
            (
                vec![good_hello(), asked(0, 1, anonymous())],
                "fresh call id above zero",
            ),
            (
                vec![good_hello(), asked(1, 77, anonymous())],
                "which no open registered",
            ),
        ];
        for (frames, says) in cases {
            let why = red(frames).await;
            assert!(why.contains(says), "{says}: {why}");
        }
        // The varint of one byte more than a frame may carry, and a frame that is no message.
        for (bytes, says) in [
            (&[0x81, 0x80, 0x80, 0x20][..], "more than"),
            (&[2, 0xff, 0xff][..], "does not decode"),
        ] {
            let why = red_bytes(bytes).await;
            assert!(why.contains(says), "{says}: {why}");
        }
    }

    #[tokio::test]
    async fn a_hello_of_another_dispatch_file_is_red() {
        let mut rig = Rig::start(WAITS, 0, "other", Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("is not the one launched"), "{why}");
    }

    #[tokio::test]
    async fn a_report_settles_the_command_it_answers() {
        let mut rig = Rig::waiting();
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let core = Arc::clone(&rig.core);
        let sent = tokio::spawn(async move { core.send(gc()).await });
        let Some(pb::child_frame::Frame::Command(command)) = peer.read().await.frame else {
            panic!("no command");
        };
        assert!(matches!(command.op, Some(pb::command::Op::Gc(_))));
        peer.send(&reported(
            command.id,
            pb::report::Outcome::Unit(Box::default()),
        ))
        .await;
        let report = sent.await.expect("joins").expect("answered");
        assert_eq!(report.id, command.id);
        assert!(matches!(report.outcome, Some(pb::report::Outcome::Unit(_))));
        assert_eq!(rig.finish(&mut peer, 0).await, Ok(0));
    }

    #[tokio::test]
    async fn a_guard_command_and_its_answer_cross_the_socket() {
        let mut rig = Rig::waiting();
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let core = Arc::clone(&rig.core);
        let guard = pb::Guard {
            requirement: vec![9],
            verifier: 4,
            method: "GET".to_owned(),
            path: "/things".to_owned(),
            authorization: Some("Bearer t".to_owned()),
            ..pb::Guard::default()
        };
        let sent =
            tokio::spawn(async move { core.send(pb::command::Op::Guard(Box::new(guard))).await });
        let Some(pb::child_frame::Frame::Command(command)) = peer.read().await.frame else {
            panic!("no command");
        };
        let Some(pb::command::Op::Guard(received)) = &command.op else {
            panic!("not a guard command: {command:?}");
        };
        assert_eq!((received.verifier, received.path.as_str()), (4, "/things"));
        assert_eq!(received.authorization.as_deref(), Some("Bearer t"));
        peer.send(&reported(
            command.id,
            pb::report::Outcome::Guarded(Box::new(pb::Guarded {
                status: 200,
                body: "passed".to_owned(),
                factory: "requireAuth".to_owned(),
                passed: true,
                ..pb::Guarded::default()
            })),
        ))
        .await;
        let report = sent.await.expect("joins").expect("answered");
        let Some(pb::report::Outcome::Guarded(guarded)) = report.outcome else {
            panic!("not a guarded report");
        };
        assert_eq!(
            (guarded.status, guarded.factory.as_str(), guarded.passed),
            (200, "requireAuth", true)
        );
        assert_eq!(rig.finish(&mut peer, 0).await, Ok(0));
    }

    #[tokio::test]
    async fn a_host_call_with_a_repeated_id_or_no_ask_is_red() {
        let anonymous = || pb::host_call::Ask::Anonymous(Box::default());
        let mut rig = Rig::waiting();
        let host = rig
            .core
            .register_host(LaneHost::detached(rig.core.name_cell()));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        peer.send(&asked(1, host, anonymous())).await;
        peer.send(&asked(1, host, anonymous())).await;
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("fresh call id above zero"), "{why}");

        let mut rig = Rig::waiting();
        let host = rig
            .core
            .register_host(LaneHost::detached(rig.core.name_cell()));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let nothing = framed(pb::child_frame::Frame::HostCall(Box::new(pb::HostCall {
            call: 1,
            host,
            ..pb::HostCall::default()
        })));
        peer.send(&nothing).await;
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("asks nothing"), "{why}");
    }

    #[test]
    fn a_client_key_shows_in_no_debug_output_and_crosses_in_its_frame() {
        let marker = "not-a-real-key";
        let identity = identity_of(ClientIdentityPem {
            chain_pem: String::new(),
            key_pem: Zeroizing::new(marker.to_owned()),
            trust_pem: String::new(),
            peer_spiffe_ids: Vec::new(),
        });
        let answer = pb::host_answer::Answer::ClientIdentity(Box::new(identity));
        let shown = format!("{answer:?}");
        let bytes = marker.as_bytes();
        assert!(
            !shown.contains(marker) && !shown.contains(&format!("{bytes:?}")),
            "{shown}"
        );
        let frame = answer_frame(1, answer);
        assert!(frame.windows(bytes.len()).any(|window| window == bytes));
    }

    #[test]
    fn the_peers_served_with_an_answer_are_framed_beside_it() {
        let marker = b"spiffe://example.test/svc/vault";
        let answer = || pb::host_answer::Answer::Credential(Vec::new());
        let framed = answer_frame(
            1,
            Served {
                answer: answer(),
                declared_peers: Some(marker.to_vec()),
            },
        );
        assert!(framed.windows(marker.len()).any(|window| window == marker));
        assert!(Served::from(answer()).declared_peers.is_none());
    }

    /// A credential source that always answers and names one peer.
    struct Pinned;

    impl CredentialSource for Pinned {
        fn current(&self, _ask: CredentialAsk) -> CredentialFuture<'_> {
            Box::pin(async {
                Ok(Credential {
                    identity: Identity {
                        subject: "ada".to_owned(),
                        org: "acme".to_owned(),
                    },
                    headers: Vec::new(),
                })
            })
        }

        fn peers(&self) -> Option<BTreeSet<String>> {
            Some(BTreeSet::from([
                "spiffe://example.test/svc/vault".to_owned()
            ]))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_served_credential_carries_the_declared_peers_and_an_error_none() {
        use pb::host_call::Ask;
        let parts = HostParts {
            credentials: Some(Arc::new(Pinned)),
            ..HostParts::default()
        };
        let host = LaneHost::new(Arc::default(), parts, tokio::runtime::Handle::current());
        let served =
            tokio::task::spawn_blocking(move || serve(&host, Ask::Credential(Box::default())))
                .await
                .expect("joins");
        assert!(matches!(
            served.answer,
            pb::host_answer::Answer::Credential(_)
        ));
        let peers = served.declared_peers.expect("declared peers");
        let peers =
            crate::wire::boundary::CredentialPeers::decode_from_slice(&peers).expect("peers");
        assert!(peers.declared);
        assert_eq!(peers.spiffe_ids, ["spiffe://example.test/svc/vault"]);

        let sourceless = LaneHost::detached(Arc::default());
        let refused = serve(&sourceless, Ask::Credential(Box::default()));
        assert!(matches!(refused.answer, pb::host_answer::Answer::Error(_)));
        assert!(refused.declared_peers.is_none());
    }

    #[tokio::test]
    async fn every_host_call_is_answered_from_the_host_of_its_client() {
        use pb::host_answer::Answer;
        use pb::host_call::Ask;
        let mut rig = Rig::waiting();
        let host = rig
            .core
            .register_host(LaneHost::detached(rig.core.name_cell()));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let asks = [
            Ask::Credential(Box::new(pb::CredentialAsk {
                refresh: true,
                ..pb::CredentialAsk::default()
            })),
            Ask::Anonymous(Box::default()),
            Ask::Unauthenticated(Box::default()),
            Ask::SpanStart(Vec::new()),
            Ask::SpanEnd(Vec::new()),
            Ask::JarLoad(Box::default()),
            Ask::JarStore(Vec::new()),
            Ask::ClientIdentity(Box::default()),
            Ask::CredentialPeers(Box::default()),
        ];
        for (call, ask) in (1_u64..).zip(asks) {
            peer.send(&asked(call, host, ask)).await;
        }
        let mut answers = std::collections::BTreeMap::new();
        for _ in 0..9 {
            let Some(pb::child_frame::Frame::HostAnswer(answer)) = peer.read().await.frame else {
                panic!("not a host answer");
            };
            answers.insert(answer.call, answer.answer);
        }
        assert!(matches!(answers[&1], Some(Answer::Error(_))));
        assert!(matches!(answers[&2], Some(Answer::Anonymous(true))));
        assert!(matches!(answers[&3], Some(Answer::Done(_))));
        assert!(matches!(answers[&4], Some(Answer::SpanStarted(_))));
        assert!(matches!(answers[&5], Some(Answer::Done(_))));
        assert!(matches!(answers[&6], Some(Answer::Done(_))));
        assert!(matches!(answers[&7], Some(Answer::Error(_))));
        assert!(matches!(answers[&8], Some(Answer::Done(_))));
        assert!(matches!(answers[&9], Some(Answer::CredentialPeers(_))));
        assert_eq!(rig.finish(&mut peer, 0).await, Ok(0));
    }

    #[tokio::test]
    async fn a_forgotten_host_is_still_answered() {
        use pb::host_answer::Answer;
        use pb::host_call::Ask;
        let mut rig = Rig::waiting();
        let host = rig
            .core
            .register_host(LaneHost::detached(rig.core.name_cell()));
        rig.core.hold(7, host);
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        peer.send(&asked(1, host, Ask::SpanStart(Vec::new()))).await;
        let Some(pb::child_frame::Frame::HostAnswer(started)) = peer.read().await.frame else {
            panic!("not a host answer");
        };
        assert!(matches!(started.answer, Some(Answer::SpanStarted(_))));
        rig.core.let_go(7);
        let asks = [
            Ask::SpanEnd(Vec::new()),
            Ask::SpanStart(Vec::new()),
            Ask::Anonymous(Box::default()),
            Ask::Credential(Box::default()),
            Ask::CredentialPeers(Box::default()),
            Ask::Unauthenticated(Box::default()),
        ];
        for (call, ask) in (2_u64..).zip(asks) {
            peer.send(&asked(call, host, ask)).await;
        }
        let mut answers = std::collections::BTreeMap::new();
        for _ in 0..6 {
            let Some(pb::child_frame::Frame::HostAnswer(answer)) = peer.read().await.frame else {
                panic!("not a host answer");
            };
            answers.insert(answer.call, answer.answer);
        }
        assert!(matches!(answers[&2], Some(Answer::Done(_))));
        assert!(matches!(&answers[&3], Some(Answer::SpanStarted(span)) if span.is_empty()));
        assert!(matches!(answers[&4], Some(Answer::Anonymous(true))));
        assert!(matches!(answers[&5], Some(Answer::Error(_))));
        assert!(matches!(
            &answers[&6],
            Some(Answer::CredentialPeers(peers))
                if crate::wire::boundary::CredentialPeers::decode_from_slice(peers).is_err()
        ));
        assert!(matches!(answers[&7], Some(Answer::Done(_))));
        assert_eq!(rig.finish(&mut peer, 0).await, Ok(0));
    }

    struct Bytes;

    impl lane::HostDispatch for Bytes {
        fn dispatch<'a>(&'a self, method: &'a str, args: &'a [u8]) -> lane::HostReplying<'a> {
            Box::pin(async move {
                Ok(match method {
                    "held" => HostReply::Held(true),
                    "unavailable" => HostReply::Unavailable,
                    _ => HostReply::Bytes(args.to_vec()),
                })
            })
        }
    }

    #[tokio::test]
    async fn a_host_interface_is_answered_until_it_ends_and_refused_after() {
        use pb::host_answer::Answer;
        let mut rig = Rig::waiting();
        let id = rig
            .core
            .register_interface(HostSlot::retained(Arc::new(Bytes)));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let ask = |method: &str| {
            pb::host_call::Ask::InterfaceCall(Box::new(pb::InterfaceCall {
                method: method.to_owned(),
                args: vec![7],
                ..pb::InterfaceCall::default()
            }))
        };
        let mut answers = Vec::new();
        for (call, method) in (1_u64..).zip(["held", "unavailable", "bytes", "held"]) {
            if call == 4 {
                rig.core.interfaces().end(id);
            }
            peer.send(&asked(call, id, ask(method))).await;
            let Some(pb::child_frame::Frame::HostAnswer(answer)) = peer.read().await.frame else {
                panic!("not a host answer");
            };
            answers.push(answer.answer);
        }
        assert!(matches!(answers[0], Some(Answer::Held(true))));
        assert!(matches!(answers[1], Some(Answer::Unavailable(_))));
        assert!(matches!(&answers[2], Some(Answer::Bytes(bytes)) if bytes == &[7]));
        assert!(matches!(answers[3], Some(Answer::Error(_))));
        assert_eq!(rig.finish(&mut peer, 0).await, Ok(0));
    }

    #[tokio::test]
    async fn a_child_that_exits_before_finish_is_red_with_its_status() {
        let mut rig = Rig::start(WAITS, 4, SHA, Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        rig.release();
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("before Finish"), "{why}");
        assert!(why.contains("exit status: 4"), "{why}");
    }

    #[tokio::test]
    async fn a_child_that_closes_its_socket_before_finish_is_red() {
        let mut rig = Rig::waiting();
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        drop(peer);
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("closed its socket before Finish"), "{why}");
    }

    /// The child of a Node worker: it ends its side of the socket after the
    /// `Finish` and exits only once the parent's side closed too.
    #[tokio::test]
    async fn the_parent_closes_its_side_once_the_child_closed_after_finish() {
        let mut rig = Rig::waiting();
        let mut peer = rig.peer_that_finished_and_closed().await;
        let mut chunk = [0_u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(10), peer.stream.read(&mut chunk))
            .await
            .expect("the parent closes its side of the socket");
        assert_eq!(read.expect("reads"), 0);
        rig.release();
        assert_eq!(rig.result().await, Ok(0));
    }

    #[tokio::test]
    async fn a_child_that_does_not_exit_after_closing_its_socket_is_killed_and_red() {
        let script = format!("echo stuck >&2; {WAITS}");
        let mut rig = Rig::start_with(
            &script,
            0,
            SHA,
            (Duration::from_secs(20), Duration::from_millis(200)),
        );
        let _peer = rig.peer_that_finished_and_closed().await;
        let why = rig.result().await.expect_err("red");
        assert!(why.contains("did not exit within"), "{why}");
        assert!(why.contains("stuck"), "{why}");
    }

    #[tokio::test]
    async fn an_exit_code_other_than_the_finish_is_red() {
        let mut rig = Rig::start(WAITS, 7, SHA, Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        let why = rig.finish(&mut peer, 0).await.expect_err("red");
        assert!(why.contains("not the 0 the Finish named"), "{why}");
    }

    #[tokio::test]
    async fn the_code_of_the_finish_is_the_code_of_the_run() {
        let mut rig = Rig::start(WAITS, 3, SHA, Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&good_hello()).await;
        assert_eq!(rig.finish(&mut peer, 3).await, Ok(3));
    }

    #[tokio::test]
    async fn stale_exports_and_other_idioms_end_the_run_with_a_finish_of_2() {
        let mut rig = Rig::start(WAITS, 2, SHA, Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&hello_of(&["a__get", "stale"], &IDIOMS)).await;
        let Some(pb::child_frame::Frame::Command(command)) = peer.read().await.frame else {
            panic!("no command");
        };
        assert!(
            matches!(command.op, Some(pb::command::Op::Finish(ref finish)) if finish.exit_code == 2)
        );
        rig.release();
        assert_eq!(rig.result().await, Ok(2));
        assert!(rig.core.ended().expect("ended").contains("stale"));

        let mut rig = Rig::start(WAITS, 2, SHA, Duration::from_secs(20));
        let mut peer = rig.peer().await;
        peer.send(&hello_of(&["a__get", "a__list"], &["await"]))
            .await;
        let Some(pb::child_frame::Frame::Command(_)) = peer.read().await.frame else {
            panic!("no command");
        };
        rig.release();
        assert_eq!(rig.result().await, Ok(2));
        assert!(rig.core.ended().expect("ended").contains("idioms"));
    }

    #[tokio::test]
    async fn a_child_that_cannot_be_spawned_is_red() {
        let core = Core::new(contract());
        let why = launch(
            &core,
            Command::new("/no/such/node"),
            SHA,
            Duration::from_secs(1),
            Duration::from_secs(1),
        )
        .await
        .expect_err("red");
        assert!(why.contains("cannot be spawned"), "{why}");
    }

    #[test]
    fn the_dispatch_file_is_the_last_argument_and_its_sha256_is_the_hello_s() {
        let file = scratch().join("dispatch.js");
        std::fs::write(&file, "dispatch").expect("written");
        let mut node = Command::new("node");
        node.arg("--flag").arg(&file);
        assert_eq!(dispatch_sha(&node), Ok(sha256_hex(b"dispatch")));
        let without_file_why = dispatch_sha(&Command::new("node")).expect_err("no file");
        assert!(
            without_file_why.contains("names no dispatch file"),
            "{without_file_why}"
        );
        let mut absent_command = Command::new("node");
        absent_command.arg(scratch().join("absent.js"));
        let unreadable_why = dispatch_sha(&absent_command).expect_err("unreadable");
        assert!(
            unreadable_why.contains("cannot be read"),
            "{unreadable_why}"
        );
    }

    #[test]
    fn the_child_runs_with_gc_exposed_once_and_keeps_its_command() {
        let mut node = Command::new("node");
        node.arg("a.js")
            .env("KEPT", "1")
            .env_remove("DROPPED")
            .current_dir("/tmp");
        let prepared = with_gc(&node);
        let args: Vec<_> = prepared.get_args().collect();
        assert_eq!(args, ["--expose-gc", "a.js"]);
        assert_eq!(prepared.get_program(), "node");
        assert_eq!(prepared.get_current_dir(), Some(Path::new("/tmp")));
        let envs: Vec<_> = prepared.get_envs().collect();
        assert!(
            envs.iter()
                .any(|(name, value)| *name == "KEPT" && *value == Some("1".as_ref()))
        );
        assert!(
            envs.iter()
                .any(|(name, value)| *name == "DROPPED" && value.is_none())
        );
        let mut exposed = Command::new("node");
        exposed.arg("--expose-gc").arg("a.js");
        let kept = with_gc(&exposed);
        let args: Vec<_> = kept.get_args().collect();
        assert_eq!(args, ["--expose-gc", "a.js"]);
    }

    #[tokio::test]
    async fn the_code_of_a_green_run_is_returned_and_a_red_one_ends_the_pump() {
        let core = Core::new(contract());
        assert_eq!(conclude(&core, Ok(5)), 5);
        assert!(core.ended().is_none());
        assert_eq!(conclude(&core, Err("why".to_owned())), 2);
        assert_eq!(core.ended(), Some("why"));
    }

    #[tokio::test]
    async fn a_run_with_no_dispatch_file_or_a_child_that_leaves_is_red_and_ends_the_pump() {
        let core = Core::new(contract());
        assert_eq!(
            start(
                &core,
                &Command::new("node"),
                Duration::from_secs(1),
                Duration::from_secs(1)
            )
            .await,
            2
        );
        assert!(
            core.ended()
                .expect("ended")
                .contains("names no dispatch file")
        );

        let file = scratch().join("dispatch.js");
        std::fs::write(&file, "dispatch").expect("written");
        let mut node = Command::new("false");
        node.arg(&file);
        let core = Core::new(contract());
        assert_eq!(
            start(
                &core,
                &node,
                Duration::from_secs(20),
                Duration::from_secs(1)
            )
            .await,
            2
        );
        assert!(core.ended().expect("ended").contains("before it connected"));
    }
}

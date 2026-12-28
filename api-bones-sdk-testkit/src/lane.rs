// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The `Lane` that carries the Rust steps' calls to a foreign dispatcher.
//!
//! Each call of the seam becomes one command of the wire; the foreign side's
//! report becomes the seam's value. Every command is counted by the census,
//! under the export it calls and the idiom it exercises, and counts as
//! answered only when the foreign side reported natively: an `unsupported`
//! reports nothing, and a `crash` ends the step with the foreign stack.

use std::sync::Arc;

use api_bones_sdk::__private::decode_call_error;
use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use api_bones_sdk::lane::{CallCtx, CatalogOp, GuardRequest, HandleOp, HostSlot, Lane, LaneValue};
use async_trait::async_trait;
use buffa::Message as _;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::census::{self, Subject, Ticket};
use crate::host::LaneHost;
use crate::pump::{Core, Lost, Shape};
use crate::step;
use crate::wire::{CallError, boundary, pb};

/// The seam's error of the failure a lane reported.
fn seam_error(failure: &CallError) -> Error {
    decode_call_error(&failure.encode_to_vec()).expect("a `CallError` decodes from its encoding")
}

/// The lane whose dispatcher answers through a [`Core`].
pub struct ForeignLane {
    core: Arc<Core>,
    runtime: Handle,
}

impl ForeignLane {
    /// The lane over `core`; the credential of each client's env is read on
    /// `runtime`.
    #[must_use]
    pub fn new(core: Arc<Core>, runtime: Handle) -> Arc<Self> {
        Arc::new(Self { core, runtime })
    }

    fn record(&self, subjects: impl IntoIterator<Item = Subject>) -> Vec<Ticket<'static>> {
        let step = step::current();
        subjects
            .into_iter()
            .map(|subject| census::record(&step, self.core.name(), subject))
            .collect()
    }

    /// The report of `op`, once the foreign side said hello.
    async fn report(&self, op: pb::command::Op) -> pb::report::Outcome {
        self.counted().await;
        self.exchange(op).await
    }

    /// Waits for the foreign side's hello and counts the command about to be
    /// sent in the census.
    async fn counted(&self) {
        self.core
            .ready()
            .await
            .unwrap_or_else(|lost| panic!("lane {} cannot run: {lost}", self.core.name()));
        census::sent();
    }

    /// The report of a call. Dropping this future while the call is in flight,
    /// which is how a Rust caller abandons it, abandons it in the foreign
    /// lane too: `tickets` come back with the report, or are reported once the
    /// lane answered the abandonment.
    async fn abandonable(
        &self,
        op: pb::command::Op,
        tickets: Vec<Ticket<'static>>,
    ) -> (pb::report::Outcome, Vec<Ticket<'static>>) {
        let step = step::current();
        self.counted().await;
        let (command, report) = match self.core.submit(op) {
            Ok(submitted) => submitted,
            Err(lost) => panic!("lane {} lost a command: {lost}", self.core.name()),
        };
        let mut in_flight = InFlight {
            core: Arc::clone(&self.core),
            runtime: self.runtime.clone(),
            command,
            step,
            tickets: Some(tickets),
        };
        let report: Result<pb::Report, Lost> = in_flight.report(report).await;
        let tickets = in_flight.disarm();
        (self.outcome(report), tickets)
    }

    /// The report of `op`, with the command left out of the census.
    async fn exchange(&self, op: pb::command::Op) -> pb::report::Outcome {
        self.outcome(self.core.send(op).await)
    }

    /// The result a report holds; a lost command or an empty report stops the
    /// step.
    fn outcome(&self, report: Result<pb::Report, Lost>) -> pb::report::Outcome {
        match report {
            Ok(report) => report.outcome.unwrap_or_else(|| {
                panic!(
                    "lane {} sent a report that holds no result",
                    self.core.name()
                )
            }),
            Err(lost) => panic!("lane {} lost a command: {lost}", self.core.name()),
        }
    }

    /// The report of an `open` of `client`, with a host registered for the
    /// client's env.
    async fn open_outcome(
        &self,
        client: &str,
        base_url: Option<String>,
        env: CallEnv,
        options: Vec<u8>,
    ) -> pb::report::Outcome {
        let host = LaneHost::new(
            self.core.name_cell(),
            env.host_parts(),
            self.runtime.clone(),
        );
        let host = self.core.register_host(host);
        let outcome = self
            .report(pb::command::Op::Open(Box::new(pb::Open {
                client: client.to_owned(),
                base_url,
                host,
                options,
                ..pb::Open::default()
            })))
            .await;
        match &outcome {
            pb::report::Outcome::Kept(id) => self.core.hold(*id, host),
            pb::report::Outcome::OpenedSdk(opened) => {
                for client in &opened.clients {
                    self.core.hold(client.id, host);
                }
            }
            _ => self.core.forget_host(host),
        }
        outcome
    }

    /// The refusal a lane answered to an `open` of `client`; an answer that is
    /// no refusal stops the step.
    fn refused_open(&self, client: &str, outcome: pb::report::Outcome) -> Error {
        match outcome {
            pb::report::Outcome::Error(failure) => seam_error(&failure),
            pb::report::Outcome::Unsupported(lacks) => {
                panic!("lane {} lacks idiom {}", self.name(), lacks.idiom)
            }
            other => {
                let _ = self.value(other, None, Vec::new());
                panic!("lane {} did not open client {client}", self.name())
            }
        }
    }

    /// Sends `op`, which exercises `idiom`, to a handle and reads the answer.
    async fn on_handle(&self, idiom: &'static str, op: pb::HandleOp) -> LaneValue {
        let tickets = self.record([Subject::Idiom(idiom)]);
        let outcome = self.report(pb::command::Op::Handle(Box::new(op))).await;
        self.value(outcome, None, tickets)
    }

    /// The seam's value of `outcome`; the command is answered natively unless
    /// the foreign side lacks what it asked for.
    fn value(
        &self,
        outcome: pb::report::Outcome,
        shape: Option<Shape>,
        tickets: Vec<Ticket<'static>>,
    ) -> LaneValue {
        use pb::report::Outcome;
        let lane = self.core.name();
        let value = match outcome {
            Outcome::Ok(bytes) => LaneValue::Ok(bytes),
            Outcome::Kept(id) => {
                self.core.note_handle(id, shape.unwrap_or(Shape::Await));
                LaneValue::Handle(id)
            }
            Outcome::Item(item) => LaneValue::Item(item.value),
            Outcome::Error(failure) => LaneValue::Error(seam_error(&failure)),
            Outcome::Unit(_) => LaneValue::Unit,
            Outcome::Span(span) => LaneValue::Span(span.id),
            Outcome::Unsupported(lacks) => return LaneValue::Unsupported(lacks.idiom),
            Outcome::Guarded(guarded) => {
                for ticket in self.record([Subject::Guard(guarded.factory.clone())]) {
                    ticket.report();
                }
                LaneValue::Guarded {
                    status: u16::try_from(guarded.status).unwrap_or_else(|_| {
                        panic!("lane {lane} answered status {}", guarded.status)
                    }),
                    body: guarded.body,
                    factory: guarded.factory,
                    passed: guarded.passed,
                }
            }
            Outcome::Crash(crash) => {
                panic!("lane {lane} crashed: {}\n{}", crash.message, crash.stack)
            }
            other @ (Outcome::Hello(_)
            | Outcome::Pull(_)
            | Outcome::OpenedSdk(_)
            | Outcome::FormatRefused(_)
            | Outcome::ChunkImports(_)) => {
                panic!("lane {lane} answered a command with {other:?}")
            }
        };
        for ticket in tickets {
            ticket.report();
        }
        value
    }

    /// The seam's value of the report of a catalog command: a refusal of the
    /// formatter is the `FormatResult` of its rule, the imports are their own
    /// encoding, and any other report is read as a call's. `tickets` are
    /// reported once the foreign side answered natively.
    fn catalog_value(
        &self,
        outcome: pb::report::Outcome,
        tickets: Vec<Ticket<'static>>,
    ) -> LaneValue {
        use pb::report::Outcome;
        let value = match outcome {
            Outcome::FormatRefused(refused) => LaneValue::Ok(refused_result(refused.rule)),
            Outcome::ChunkImports(imports) => LaneValue::Ok(imports.encode_to_vec()),
            other => return self.value(other, None, tickets),
        };
        for ticket in tickets {
            ticket.report();
        }
        value
    }
}

/// A call whose report is awaited. Dropped before [`InFlight::disarm`], it
/// tells the foreign side to abandon the call.
struct InFlight {
    core: Arc<Core>,
    runtime: Handle,
    command: u64,
    step: String,
    /// The tickets of the call; `None` once disarmed.
    tickets: Option<Vec<Ticket<'static>>>,
}

impl InFlight {
    async fn report(&mut self, report: oneshot::Receiver<pb::Report>) -> Result<pb::Report, Lost> {
        self.core.await_report(self.command, report).await
    }

    /// The call ended: its tickets, and nothing left to abandon.
    fn disarm(&mut self) -> Vec<Ticket<'static>> {
        self.tickets.take().unwrap_or_default()
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let Some(tickets) = self.tickets.take() else {
            return;
        };
        let command = self.command;
        self.core.withdraw(command);
        let abort = census::record(&self.step, self.core.name(), Subject::Idiom("abort"));
        census::sent();
        let core = Arc::clone(&self.core);
        self.runtime.spawn(async move {
            let op = pb::command::Op::Abandon(Box::new(pb::Abandon {
                command,
                ..pb::Abandon::default()
            }));
            match core.send(op).await.map(|report| report.outcome) {
                Ok(Some(pb::report::Outcome::Unit(_))) => {
                    abort.report();
                    for ticket in tickets {
                        ticket.report();
                    }
                }
                other => eprintln!(
                    "lane {} did not abandon command {command}: {other:?}",
                    core.name()
                ),
            }
        });
    }
}

/// The command of a catalog operation.
fn catalog_command(op: CatalogOp) -> pb::Catalog {
    use pb::catalog::Op;
    let op = match op {
        CatalogOp::Render {
            call_error,
            locale,
            time_zone,
            load_first,
        } => Op::Render(Box::new(pb::CatalogRender {
            call_error,
            locale,
            time_zone,
            load_first,
            ..pb::CatalogRender::default()
        })),
        CatalogOp::Load { locale } => Op::Load(Box::new(pb::CatalogLoad {
            locale,
            ..pb::CatalogLoad::default()
        })),
        CatalogOp::Chunks => Op::Chunks(Box::default()),
    };
    pb::Catalog {
        op: Some(op),
        ..pb::Catalog::default()
    }
}

/// The `FormatResult` bytes of a formatter that refused with `rule`.
fn refused_result(rule: String) -> Vec<u8> {
    boundary::FormatResult {
        outcome: Some(boundary::format_result::Outcome::RefusedRule(rule)),
        ..boundary::FormatResult::default()
    }
    .encode_to_vec()
}

/// What a call to `export` of `shape` exercises: the export and its shape's
/// idiom. An export `l2-methods.json` does not list, such as a `test_only` one,
/// has no shape, is awaited, and is counted only when the foreign side answers
/// it.
fn call_subjects(export: &str, shape: Option<Shape>) -> [Subject; 2] {
    [
        Subject::Export(export.to_owned()),
        Subject::Idiom(shape.unwrap_or(Shape::Await).idiom()),
    ]
}

/// The idiom a handle operation exercises; a read is that of the shape of the
/// handle, reading ahead and reading the first page alone are each their own.
fn handle_idiom(op: HandleOp, shape: Option<Shape>) -> &'static str {
    match op {
        HandleOp::Next => shape.unwrap_or(Shape::Await).idiom(),
        HandleOp::Cancel => "cancel",
        HandleOp::Span => "span",
        HandleOp::Drop => "drop",
        HandleOp::Prefetch(_) => "prefetch",
        HandleOp::FirstPage => "first_page",
        HandleOp::Release => "object.release",
    }
}

fn wire_ctx(ctx: &CallCtx) -> pb::CallCtx {
    pb::CallCtx {
        traceparent: ctx.traceparent.clone().unwrap_or_default(),
        tracestate: ctx.tracestate.clone().unwrap_or_default(),
        baggage: ctx.baggage.clone().unwrap_or_default(),
        prefetch: ctx.prefetch.map(u32::from),
        ..pb::CallCtx::default()
    }
}

#[async_trait]
impl Lane for ForeignLane {
    fn name(&self) -> &'static str {
        self.core.name()
    }

    async fn open(
        &self,
        client: &'static str,
        base_url: &str,
        env: CallEnv,
        options: Vec<u8>,
    ) -> Result<u64, Error> {
        let outcome = self
            .open_outcome(client, Some(base_url.to_owned()), env, options)
            .await;
        match outcome {
            pb::report::Outcome::Kept(id) => Ok(id),
            other => Err(self.refused_open(client, other)),
        }
    }

    async fn open_sdk(
        &self,
        sdk: &'static str,
        base_url: Option<&str>,
        env: CallEnv,
    ) -> Result<Vec<(String, u64)>, Error> {
        let outcome = self
            .open_outcome(sdk, base_url.map(str::to_owned), env, Vec::new())
            .await;
        match outcome {
            pb::report::Outcome::OpenedSdk(opened) => Ok(opened
                .clients
                .into_iter()
                .map(|opened| (opened.client, opened.id))
                .collect()),
            other => Err(self.refused_open(sdk, other)),
        }
    }

    async fn call(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        ctx: CallCtx,
    ) -> LaneValue {
        self.call_objects(client, export, args, Vec::new(), ctx)
            .await
    }

    async fn call_objects(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        ctx: CallCtx,
    ) -> LaneValue {
        self.call_hosts(client, export, args, objects, Vec::new(), ctx)
            .await
    }

    async fn call_hosts(
        &self,
        client: u64,
        export: &'static str,
        args: Vec<u8>,
        objects: Vec<u64>,
        hosts: Vec<HostSlot>,
        ctx: CallCtx,
    ) -> LaneValue {
        let shape = self.core.contract().shape(export);
        let tickets = shape.map_or_else(Vec::new, |_| self.record(call_subjects(export, shape)));
        let hosts: Vec<(u64, bool)> = hosts
            .into_iter()
            .map(|slot| {
                let retained = slot.is_retained();
                (self.core.register_interface(slot), retained)
            })
            .collect();
        let op = pb::command::Op::Call(Box::new(pb::Call {
            client,
            export: export.to_owned(),
            args,
            ctx: Some(wire_ctx(&ctx)).into(),
            objects: objects.clone(),
            hosts: hosts.iter().map(|(id, _)| *id).collect(),
            ..pb::Call::default()
        }));
        let (outcome, mut tickets) = self.abandonable(op, tickets).await;
        if shape.is_none() && !matches!(outcome, pb::report::Outcome::Unsupported(_)) {
            tickets = self.record(call_subjects(export, shape));
        }
        let value = self.value(outcome, shape, tickets);
        let failed = matches!(value, LaneValue::Error(_) | LaneValue::Unsupported(_));
        let owner = match &value {
            LaneValue::Handle(object) => *object,
            _ => client,
        };
        // A returned object keeps the host of the client that made it, and
        // whatever took objects keeps theirs.
        if let LaneValue::Handle(kept) = &value {
            self.core.hold_as(*kept, &[client]);
        }
        if !failed {
            self.core.hold_as(owner, &objects);
        }
        let interfaces = self.core.interfaces();
        for (id, retained) in hosts {
            if retained && !failed {
                interfaces.keep(id, owner);
            } else {
                interfaces.end(id);
            }
        }
        value
    }

    async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue {
        use pb::handle_op::Kind;
        let (kind, arg) = match op {
            HandleOp::Next => (Kind::KIND_NEXT, 0),
            HandleOp::Cancel => (Kind::KIND_CANCEL, 0),
            HandleOp::Span => (Kind::KIND_SPAN, 0),
            HandleOp::Drop => (Kind::KIND_DROP, 0),
            HandleOp::Prefetch(pages) => (Kind::KIND_PREFETCH, u32::from(pages)),
            HandleOp::FirstPage => (Kind::KIND_FIRST_PAGE, 0),
            HandleOp::Release => (Kind::KIND_RELEASE, 0),
        };
        let idiom = handle_idiom(op, self.core.handle_shape(handle));
        let sent = pb::HandleOp {
            handle,
            kind: kind.into(),
            arg,
            ..pb::HandleOp::default()
        };
        let value = self.on_handle(idiom, sent).await;
        if matches!(op, HandleOp::Drop | HandleOp::Release) {
            self.core.forget_handle(handle);
        }
        value
    }

    async fn resume_at(&self, handle: u64, cursor: String) -> LaneValue {
        let sent = pb::HandleOp {
            handle,
            kind: pb::handle_op::Kind::KIND_RESUME_AT.into(),
            cursor,
            ..pb::HandleOp::default()
        };
        self.on_handle("resume_at", sent).await
    }

    fn forget(&self, id: u64) {
        let sent = pb::HandleOp {
            handle: id,
            kind: pb::handle_op::Kind::KIND_DROP.into(),
            ..pb::HandleOp::default()
        };
        // Queued before this returns, so the foreign side releases it ahead of
        // any later command. It stays out of the census, being no call under
        // test; a run that has ended holds nothing to release.
        let Ok((command, report)) = self.core.submit(pb::command::Op::Handle(Box::new(sent)))
        else {
            return;
        };
        let core = Arc::clone(&self.core);
        self.runtime.spawn(async move {
            // Lost only when the run ends first.
            if let Ok(report) = core.await_report(command, report).await
                && !matches!(report.outcome, Some(pb::report::Outcome::Unit(_)))
            {
                core.end(
                    2,
                    &format!("forgetting id {id} was answered {:?}", report.outcome),
                );
            }
            // Only an object a call returned has a shape and may own a retained
            // host interface; a client's interfaces outlive it.
            if core.handle_shape(id).is_some() {
                core.forget_handle(id);
            } else {
                core.let_go(id);
            }
        });
    }

    async fn gc(&self) -> LaneValue {
        let tickets = self.record([Subject::Idiom("gc")]);
        let outcome = self.report(pb::command::Op::Gc(Box::default())).await;
        self.value(outcome, None, tickets)
    }

    async fn gc_objects(&self) -> LaneValue {
        let tickets = self.record([Subject::Idiom("object.collect")]);
        let outcome = self
            .report(pb::command::Op::Gc(Box::new(pb::Gc {
                objects: true,
                ..pb::Gc::default()
            })))
            .await;
        self.value(outcome, None, tickets)
    }

    /// Clears the revision cache of this process, which the in-process
    /// dispatchers share, then tells the foreign side to clear its own, so a
    /// scenario starts from none. The command is not a call under test: it is
    /// never counted.
    async fn reset(&self) {
        api_bones_sdk_ffi::__testkit::clear();
        self.core
            .ready()
            .await
            .unwrap_or_else(|lost| panic!("lane {} cannot run: {lost}", self.core.name()));
        match self.exchange(pb::command::Op::Reset(Box::default())).await {
            pb::report::Outcome::Unit(_) => {}
            other => panic!(
                "lane {} did not answer a reset with a unit: {other:?}",
                self.core.name()
            ),
        }
    }

    /// `Some` only when the foreign side said in its hello that it formats and
    /// loads catalogs itself; otherwise the caller formats in the Rust core it
    /// links. A render and a load are counted under their idiom, the chunk
    /// imports as a command alone.
    async fn catalog(&self, op: CatalogOp) -> Option<LaneValue> {
        let hello = self
            .core
            .ready()
            .await
            .unwrap_or_else(|lost| panic!("lane {} cannot run: {lost}", self.core.name()));
        if !hello.catalogs {
            return None;
        }
        let tickets = match &op {
            CatalogOp::Render { .. } => self.record([Subject::Idiom("catalog.render")]),
            CatalogOp::Load { .. } => self.record([Subject::Idiom("catalog.load")]),
            CatalogOp::Chunks => Vec::new(),
        };
        let outcome = self
            .report(pb::command::Op::Catalog(Box::new(catalog_command(op))))
            .await;
        Some(self.catalog_value(outcome, tickets))
    }

    /// The command is counted under the idiom `guard`, so one the foreign side
    /// answers `unsupported` stays unreported; an answer also counts the
    /// factory it ran.
    async fn guard(&self, request: GuardRequest) -> LaneValue {
        let tickets = self.record([Subject::Idiom("guard")]);
        let outcome = self
            .report(pb::command::Op::Guard(Box::new(pb::Guard {
                requirement: request.requirement,
                verifier: request.verifier,
                method: request.method,
                path: request.path,
                authorization: request.authorization,
                ..pb::Guard::default()
            })))
            .await;
        self.value(outcome, None, tickets)
    }

    /// Left out of the census: a `__testkit_` export is a seam of the test, not
    /// an export under test.
    async fn testkit(&self, object: u64, export: &'static str, args: Vec<u8>) -> LaneValue {
        let outcome = self
            .exchange(pb::command::Op::Testkit(Box::new(pb::Testkit {
                export: export.to_owned(),
                object,
                args,
                ..pb::Testkit::default()
            })))
            .await;
        self.value(outcome, None, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use api_bones_sdk::__private::encode_call_error;

    use std::sync::Mutex;

    use super::*;
    use crate::census::IDIOMS;
    use crate::pump::fixtures::{
        answer, catalog_advertising_hello, command, contract, good_hello, pull,
    };

    /// A foreign side that answers every command with what `answers` says.
    fn foreign(
        core: &Arc<Core>,
        answers: impl Fn(&pb::Command) -> pb::report::Outcome + Send + Sync + 'static,
    ) -> Arc<Mutex<Vec<pb::Command>>> {
        foreign_saying(core, good_hello(), answers)
    }

    /// [`foreign`] whose first report is `hello`.
    fn foreign_saying(
        core: &Arc<Core>,
        hello: Vec<u8>,
        answers: impl Fn(&pb::Command) -> pb::report::Outcome + Send + Sync + 'static,
    ) -> Arc<Mutex<Vec<pb::Command>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let core = Arc::clone(core);
        let answers = Arc::new(answers);
        tokio::spawn(async move {
            let mut report = hello;
            while let Some(bytes) = core.next(&report).await {
                report = pull();
                let sent = command(&bytes);
                if matches!(sent.op, Some(pb::command::Op::Finish(_))) {
                    break;
                }
                log.lock().expect("lock").push(sent.clone());
                let (core, answers) = (Arc::clone(&core), Arc::clone(&answers));
                tokio::spawn(async move {
                    core.next(&answer(sent.id, answers(&sent))).await;
                });
            }
        });
        seen
    }

    /// The report of a failure with `error`.
    fn failed(error: &Error) -> pb::report::Outcome {
        let failure = crate::wire::decode_failure(&encode_call_error(error)).expect("decodes");
        pb::report::Outcome::Error(Box::new(failure))
    }

    /// A foreign side whose first answer is a failure that is no `CallError`.
    fn unreadable_failure(core: &Arc<Core>) {
        let core = Arc::clone(core);
        tokio::spawn(async move {
            let first = core.next(&good_hello()).await.expect("a command");
            let mut report = buffa::Message::encode_to_vec(&pb::Report {
                id: command(&first).id,
                ..pb::Report::default()
            });
            // Field 8, `error`, holding two bytes that are no message.
            report.extend_from_slice(&[0x42, 0x02, 0xff, 0xff]);
            core.next(&report).await;
        });
    }

    fn lane_over(core: &Arc<Core>) -> Arc<ForeignLane> {
        ForeignLane::new(Arc::clone(core), Handle::current())
    }

    fn unit() -> pb::report::Outcome {
        pb::report::Outcome::Unit(Box::default())
    }

    fn ctx() -> CallCtx {
        CallCtx {
            traceparent: Some("00-trace".to_owned()),
            tracestate: Some("k=v".to_owned()),
            baggage: Some("user=ada".to_owned()),
            prefetch: Some(2),
        }
    }

    /// A foreign side that hands every command to the test and answers none.
    fn held(core: &Arc<Core>) -> tokio::sync::mpsc::UnboundedReceiver<pb::Command> {
        let (seen, commands) = tokio::sync::mpsc::unbounded_channel();
        let core = Arc::clone(core);
        tokio::spawn(async move {
            let mut report = good_hello();
            while let Some(bytes) = core.next(&report).await {
                report = pull();
                if seen.send(command(&bytes)).is_err() {
                    break;
                }
            }
        });
        commands
    }

    /// A call dropped while the foreign side holds it.
    struct Dropped {
        core: Arc<Core>,
        before: crate::census::Summary,
        sent: pb::Command,
        abandon: pb::Command,
        commands: tokio::sync::mpsc::UnboundedReceiver<pb::Command>,
    }

    async fn dropped_in_flight() -> Dropped {
        let core = Core::new(contract());
        let mut commands = held(&core);
        let lane = lane_over(&core);
        let before = census::global().count();
        let call = tokio::spawn(async move { lane.call(1, "a__get", Vec::new(), ctx()).await });
        let sent = commands.recv().await.expect("the call");
        call.abort();
        let abandon = commands.recv().await.expect("the abandonment");
        Dropped {
            core,
            before,
            sent,
            abandon,
            commands,
        }
    }

    #[tokio::test]
    async fn a_call_dropped_in_flight_is_abandoned_in_the_lane() {
        let Dropped {
            core,
            before,
            sent,
            abandon,
            commands: _commands,
        } = dropped_in_flight().await;
        let Some(pb::command::Op::Abandon(abandoned)) = &abandon.op else {
            panic!("not an abandonment: {abandon:?}");
        };
        assert_eq!(abandoned.command, sent.id);
        // The late report of the abandoned call settles nothing.
        core.next(&answer(sent.id, unit())).await;
        assert_eq!(census::global().count().reported, before.reported);
        core.next(&answer(abandon.id, unit())).await;
        // The call's export and idiom, and the abandonment.
        while census::global().count().reported < before.reported + 3 {
            tokio::task::yield_now().await;
        }
        assert_eq!(census::global().count().commands, before.commands + 3);
    }

    #[tokio::test]
    async fn an_abandonment_not_answered_with_unit_leaves_its_tickets_unreported() {
        for outcome in [Some(pb::report::Outcome::Ok(vec![1])), None] {
            let Dropped {
                core,
                before,
                abandon,
                commands: _commands,
                ..
            } = dropped_in_flight().await;
            let report = match outcome {
                Some(outcome) => answer(abandon.id, outcome),
                None => buffa::Message::encode_to_vec(&pb::Report {
                    id: abandon.id,
                    ..pb::Report::default()
                }),
            };
            core.next(&report).await;
            // The abandoning task lets go of the core once it handled the
            // answer; the test and the foreign side keep it.
            while Arc::strong_count(&core) > 2 {
                tokio::task::yield_now().await;
            }
            let after = census::global().count();
            assert_eq!(after.commands, before.commands + 3);
            assert_eq!(after.reported, before.reported);
        }
    }

    #[tokio::test]
    async fn a_call_that_got_its_report_is_not_abandoned() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| unit());
        let lane = lane_over(&core);
        lane.call(1, "a__get", Vec::new(), ctx()).await;
        lane.gc().await;
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 2);
        assert!(matches!(seen[1].op, Some(pb::command::Op::Gc(_))));
    }

    #[tokio::test]
    async fn a_guarded_request_crosses_whole_and_its_answer_comes_back() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| {
            pb::report::Outcome::Guarded(Box::new(pb::Guarded {
                status: 403,
                body: "no".to_owned(),
                factory: "requireGrant".to_owned(),
                passed: false,
                ..pb::Guarded::default()
            }))
        });
        let value = lane_over(&core)
            .guard(GuardRequest {
                requirement: vec![9],
                verifier: 4,
                method: "GET".to_owned(),
                path: "/things?x=1".to_owned(),
                authorization: Some("Bearer t".to_owned()),
            })
            .await;
        assert_eq!(
            value,
            LaneValue::Guarded {
                status: 403,
                body: "no".to_owned(),
                factory: "requireGrant".to_owned(),
                passed: false,
            }
        );
        let seen = seen.lock().expect("seen");
        let Some(pb::command::Op::Guard(sent)) = &seen[0].op else {
            panic!("a guard command: {:?}", seen[0]);
        };
        assert_eq!(sent.requirement, [9]);
        assert_eq!(sent.verifier, 4);
        assert_eq!(sent.method, "GET");
        assert_eq!(sent.path, "/things?x=1");
        assert_eq!(sent.authorization.as_deref(), Some("Bearer t"));
    }

    #[tokio::test]
    async fn a_call_carries_its_export_args_and_context_and_a_result_comes_back_as_ok() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Ok(vec![1, 2]));
        let lane = lane_over(&core);
        let value = lane.call(7, "a__get", vec![9], ctx()).await;
        assert_eq!(value, LaneValue::Ok(vec![1, 2]));
        assert_eq!(lane.name(), "kotlin");
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Call(call)) = &seen[0].op else {
            panic!("not a call");
        };
        assert_eq!(
            (call.client, call.export.as_str(), call.args.as_slice()),
            (7, "a__get", &[9][..])
        );
        let sent = call.ctx.as_option().expect("a context");
        assert_eq!(sent.traceparent, "00-trace");
        assert_eq!(sent.tracestate, "k=v");
        assert_eq!(sent.prefetch, Some(2));
        assert_eq!(sent.baggage, "user=ada");
        assert_eq!(wire_ctx(&CallCtx::default()).prefetch, None);
    }

    #[tokio::test]
    async fn a_call_is_counted_under_its_export_and_idiom_and_counts_as_answered() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| pb::report::Outcome::Ok(Vec::new()));
        let lane = lane_over(&core);
        let before = census::global().count();
        step::set("When the caller gets it");
        let _ = lane.call(1, "a__get", Vec::new(), CallCtx::default()).await;
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 2);
        assert_eq!(after.reported - before.reported, 2);
    }

    #[tokio::test]
    async fn a_testkit_export_crosses_whole_and_a_refusal_comes_back() {
        let core = Core::new(contract());
        let seen = foreign(&core, |sent| match &sent.op {
            Some(pb::command::Op::Testkit(run)) if run.object == 12 => {
                pb::report::Outcome::Ok(vec![4])
            }
            _ => pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "testkit object 13".to_owned(),
                ..pb::Unsupported::default()
            })),
        });
        let lane = lane_over(&core);
        assert_eq!(
            lane.testkit(12, "__testkit_peek", vec![1]).await,
            LaneValue::Ok(vec![4])
        );
        assert_eq!(
            lane.testkit(13, "__testkit_peek", Vec::new()).await,
            LaneValue::Unsupported("testkit object 13".to_owned())
        );
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Testkit(run)) = &seen[0].op else {
            panic!("not a testkit command");
        };
        assert_eq!(
            (run.export.as_str(), run.object, run.args.as_slice()),
            ("__testkit_peek", 12, &[1][..])
        );
    }

    #[tokio::test]
    async fn a_reset_reaches_the_foreign_side_and_is_never_counted() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| unit());
        let lane = lane_over(&core);
        let before = census::global().count();
        step::set("Given a clean slate");
        lane.reset().await;
        let after = census::global().count();
        assert_eq!(after.commands, before.commands);
        assert_eq!(after.reported, before.reported);
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 1);
        assert!(matches!(seen[0].op, Some(pb::command::Op::Reset(_))));
    }

    #[tokio::test]
    #[should_panic(expected = "did not answer a reset with a unit")]
    async fn a_reset_the_foreign_side_does_not_answer_with_a_unit_stops_the_step() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| pb::report::Outcome::Ok(Vec::new()));
        lane_over(&core).reset().await;
    }

    #[tokio::test]
    async fn an_export_the_contract_does_not_declare_is_unsupported_and_never_counted() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |sent| {
            let Some(pb::command::Op::Call(call)) = &sent.op else {
                panic!("not a call");
            };
            pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: format!("export {}", call.export),
                ..pb::Unsupported::default()
            }))
        });
        let lane = lane_over(&core);
        let before = census::global().count();
        let value = lane
            .call(0, "a__not_an_export", Vec::new(), CallCtx::default())
            .await;
        assert_eq!(
            value,
            LaneValue::Unsupported("export a__not_an_export".to_owned())
        );
        assert_eq!(census::global().count(), before);
    }

    #[tokio::test]
    async fn an_answered_export_the_contract_does_not_list_is_counted() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| pb::report::Outcome::Ok(vec![7]));
        let lane = lane_over(&core);
        let before = census::global().count();
        let value = lane
            .call(0, "a__seeded", Vec::new(), CallCtx::default())
            .await;
        assert_eq!(value, LaneValue::Ok(vec![7]));
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 2);
        assert_eq!(after.reported - before.reported, 2);
    }

    #[tokio::test]
    async fn an_unsupported_call_of_a_declared_export_stays_unanswered() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "list".to_owned(),
                ..pb::Unsupported::default()
            }))
        });
        let lane = lane_over(&core);
        let before = census::global().count();
        let value = lane
            .call(1, "a__list", Vec::new(), CallCtx::default())
            .await;
        assert_eq!(value, LaneValue::Unsupported("list".to_owned()));
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 2);
        assert_eq!(after.reported, before.reported);
    }

    #[tokio::test]
    async fn an_unsupported_guard_command_stays_unanswered() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "guard".to_owned(),
                ..pb::Unsupported::default()
            }))
        });
        let before = census::global().count();
        let value = lane_over(&core)
            .guard(GuardRequest {
                requirement: Vec::new(),
                verifier: 1,
                method: "GET".to_owned(),
                path: "/".to_owned(),
                authorization: None,
            })
            .await;
        assert_eq!(value, LaneValue::Unsupported("guard".to_owned()));
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 1);
        assert_eq!(after.reported, before.reported);
    }

    #[tokio::test]
    async fn a_list_call_returns_a_handle_whose_reads_are_counted_as_list_reads() {
        let core = Core::new(contract());
        let seen = foreign(&core, |sent| match &sent.op {
            Some(pb::command::Op::Call(_)) => pb::report::Outcome::Kept(41),
            Some(pb::command::Op::Handle(op)) => match op.kind.as_known() {
                Some(pb::handle_op::Kind::KIND_NEXT | pb::handle_op::Kind::KIND_FIRST_PAGE) => {
                    pb::report::Outcome::Item(Box::new(pb::Item {
                        value: Some(vec![5]),
                        ..pb::Item::default()
                    }))
                }
                Some(pb::handle_op::Kind::KIND_SPAN) => {
                    pb::report::Outcome::Span(Box::new(pb::Span {
                        id: Some("s1".to_owned()),
                        ..pb::Span::default()
                    }))
                }
                _ => pb::report::Outcome::Unit(Box::default()),
            },
            _ => unit(),
        });
        let lane = lane_over(&core);
        assert_eq!(
            lane.call(1, "a__list", Vec::new(), CallCtx::default())
                .await,
            LaneValue::Handle(41)
        );
        assert_eq!(core.handle_shape(41), Some(Shape::List));
        assert_eq!(
            lane.handle(41, HandleOp::Next).await,
            LaneValue::Item(Some(vec![5]))
        );
        assert_eq!(
            lane.handle(41, HandleOp::Span).await,
            LaneValue::Span(Some("s1".to_owned()))
        );
        assert_eq!(
            lane.handle(41, HandleOp::Prefetch(3)).await,
            LaneValue::Unit
        );
        assert_eq!(
            lane.handle(41, HandleOp::FirstPage).await,
            LaneValue::Item(Some(vec![5]))
        );
        assert_eq!(lane.resume_at(41, "c2".to_owned()).await, LaneValue::Unit);
        assert_eq!(lane.handle(41, HandleOp::Cancel).await, LaneValue::Unit);
        assert_eq!(lane.handle(41, HandleOp::Drop).await, LaneValue::Unit);
        assert_eq!(core.handle_shape(41), None);
        let seen = seen.lock().expect("lock");
        let ops: Vec<_> = seen[1..]
            .iter()
            .map(|sent| {
                let Some(pb::command::Op::Handle(op)) = &sent.op else {
                    panic!("not a handle op");
                };
                (op.handle, op.kind.as_known(), op.arg)
            })
            .collect();
        assert_eq!(
            ops,
            [
                (41, Some(pb::handle_op::Kind::KIND_NEXT), 0),
                (41, Some(pb::handle_op::Kind::KIND_SPAN), 0),
                (41, Some(pb::handle_op::Kind::KIND_PREFETCH), 3),
                (41, Some(pb::handle_op::Kind::KIND_FIRST_PAGE), 0),
                (41, Some(pb::handle_op::Kind::KIND_RESUME_AT), 0),
                (41, Some(pb::handle_op::Kind::KIND_CANCEL), 0),
                (41, Some(pb::handle_op::Kind::KIND_DROP), 0),
            ]
        );
    }

    #[test]
    fn reading_ahead_and_reading_the_first_page_alone_are_idioms_of_their_own() {
        assert_eq!(
            call_subjects("a__list", Some(Shape::List)),
            [
                Subject::Export("a__list".to_owned()),
                Subject::Idiom("list"),
            ]
        );
        assert_eq!(
            call_subjects("a__seeded", None),
            [
                Subject::Export("a__seeded".to_owned()),
                Subject::Idiom("await"),
            ]
        );
        let list = Some(Shape::List);
        assert_eq!(handle_idiom(HandleOp::Prefetch(2), list), "prefetch");
        assert_eq!(handle_idiom(HandleOp::FirstPage, list), "first_page");
        assert_eq!(handle_idiom(HandleOp::Next, list), "list");
        assert_eq!(handle_idiom(HandleOp::Next, None), "await");
        assert_eq!(handle_idiom(HandleOp::Cancel, list), "cancel");
        assert_eq!(handle_idiom(HandleOp::Span, list), "span");
        assert_eq!(handle_idiom(HandleOp::Drop, list), "drop");
        for idiom in ["prefetch", "first_page", "resume_at"] {
            assert!(IDIOMS.contains(&idiom), "{idiom} is not a census idiom");
        }
    }

    #[tokio::test]
    async fn an_exhausted_handle_reads_none_and_a_gc_is_a_unit() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |sent| match &sent.op {
            Some(pb::command::Op::Handle(_)) => pb::report::Outcome::Item(Box::default()),
            _ => unit(),
        });
        let lane = lane_over(&core);
        assert_eq!(lane.handle(3, HandleOp::Next).await, LaneValue::Item(None));
        assert_eq!(lane.gc().await, LaneValue::Unit);
    }

    use crate::host::Kept;

    struct Held;

    impl api_bones_sdk::lane::HostDispatch for Held {
        fn dispatch<'a>(
            &'a self,
            _method: &'a str,
            _args: &'a [u8],
        ) -> api_bones_sdk::lane::HostReplying<'a> {
            Box::pin(async { Ok(api_bones_sdk::lane::HostReply::Held(true)) })
        }
    }

    #[tokio::test]
    async fn a_call_that_takes_objects_names_them_and_an_object_returned_is_a_kept_id() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Kept(52));
        let lane = lane_over(&core);
        let value = lane
            .call_objects(7, "a__get", vec![9], vec![51, 52], ctx())
            .await;
        assert_eq!(value, LaneValue::Handle(52));
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Call(call)) = &seen[0].op else {
            panic!("not a call");
        };
        assert_eq!(call.objects, [51, 52]);
        assert_eq!(call.args, [9]);
    }

    #[tokio::test]
    async fn a_call_names_its_host_interfaces_and_keeps_only_the_retained_ones() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Ok(Vec::new()));
        let lane = lane_over(&core);
        let hosts = vec![
            HostSlot::retained(Arc::new(Held)),
            HostSlot::retained(Arc::new(Held)),
        ];
        lane.call_hosts(7, "a__get", Vec::new(), Vec::new(), hosts, ctx())
            .await;
        let named = {
            let seen = seen.lock().expect("lock");
            let Some(pb::command::Op::Call(call)) = &seen[0].op else {
                panic!("not a call");
            };
            call.hosts.clone()
        };
        assert_eq!(named.len(), 2);
        assert_ne!(named[0], named[1]);
        for id in &named {
            assert!(matches!(core.interfaces().get(*id), Some(Kept::Live(_))));
        }
        core.forget_handle(7);
        for id in &named {
            assert!(matches!(core.interfaces().get(*id), Some(Kept::Ended)));
        }
    }

    /// The host interface ids of the call `seen` holds first.
    fn named_hosts(seen: &Mutex<Vec<pb::Command>>) -> Vec<u64> {
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Call(call)) = &seen[0].op else {
            panic!("not a call");
        };
        call.hosts.clone()
    }

    #[tokio::test]
    async fn a_call_that_fails_ends_even_its_retained_hosts() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| failed(&Error::invalid_argument("bad")));
        let hosts = vec![HostSlot::retained(Arc::new(Held))];
        let value = lane_over(&core)
            .call_hosts(7, "a__get", Vec::new(), Vec::new(), hosts, ctx())
            .await;
        assert!(matches!(value, LaneValue::Error(_)), "{value:?}");
        let named = named_hosts(&seen);
        assert_eq!(named.len(), 1);
        assert!(matches!(core.interfaces().get(named[0]), Some(Kept::Ended)));
    }

    #[tokio::test]
    async fn a_borrowed_host_ends_with_its_successful_call() {
        use api_bones_sdk::lane::{Host, Remote};
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Ok(Vec::new()));
        let remote = Remote::opened(lane_over(&core), "a", 7, CallEnv::anonymous());
        let host = Held;
        let value = remote
            .call_hosts(
                "a__get",
                Vec::new(),
                Vec::new(),
                vec![Host::Borrowed(&host)],
            )
            .await;
        assert_eq!(value, LaneValue::Ok(Vec::new()));
        let named = named_hosts(&seen);
        assert_eq!(named.len(), 1);
        assert!(matches!(core.interfaces().get(named[0]), Some(Kept::Ended)));
    }

    #[tokio::test]
    async fn a_plain_call_names_no_objects() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Ok(Vec::new()));
        lane_over(&core)
            .call(7, "a__get", Vec::new(), CallCtx::default())
            .await;
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Call(call)) = &seen[0].op else {
            panic!("not a call");
        };
        assert_eq!(call.objects.len(), 0);
    }

    #[tokio::test]
    async fn releasing_an_object_is_one_counted_release_and_collecting_objects_sets_the_flag() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| unit());
        let lane = lane_over(&core);
        let before = census::global().count();
        step::set("When the object is released and collected");
        assert_eq!(lane.handle(52, HandleOp::Release).await, LaneValue::Unit);
        assert_eq!(lane.gc_objects().await, LaneValue::Unit);
        assert_eq!(lane.gc().await, LaneValue::Unit);
        let after = census::global().count();
        assert_eq!(after.commands - before.commands, 3);
        assert_eq!(after.reported - before.reported, 3);
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Handle(release)) = &seen[0].op else {
            panic!("not a handle op");
        };
        assert_eq!(
            (release.handle, release.kind.as_known()),
            (52, Some(pb::handle_op::Kind::KIND_RELEASE))
        );
        let Some(pb::command::Op::Gc(objects)) = &seen[1].op else {
            panic!("not a gc");
        };
        assert!(objects.objects);
        let Some(pb::command::Op::Gc(plain)) = &seen[2].op else {
            panic!("not a gc");
        };
        assert!(!plain.objects);
        assert_eq!(handle_idiom(HandleOp::Release, None), "object.release");
    }

    #[tokio::test]
    async fn a_typed_error_of_the_foreign_side_decodes_to_the_error() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| failed(&Error::canceled()));
        let lane = lane_over(&core);
        let LaneValue::Error(error) = lane.call(1, "a__get", Vec::new(), CallCtx::default()).await
        else {
            panic!("not an error");
        };
        assert_eq!(error.code, Error::canceled().code);
    }

    #[tokio::test]
    #[should_panic(expected = "crashed: boom\nat here")]
    async fn a_crash_of_the_foreign_side_fails_the_step_with_its_message_and_stack() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            pb::report::Outcome::Crash(Box::new(pb::Crash {
                message: "boom".to_owned(),
                stack: "at here".to_owned(),
                ..pb::Crash::default()
            }))
        });
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    #[should_panic(expected = "does not decode")]
    async fn an_error_that_does_not_decode_fails_the_step() {
        let core = Core::new(contract());
        unreadable_failure(&core);
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    #[should_panic(expected = "answered a command with")]
    async fn a_report_that_is_no_answer_fails_the_step() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| pb::report::Outcome::OpenedSdk(Box::default()));
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    #[should_panic(expected = "holds no result")]
    async fn a_report_without_a_result_fails_the_step() {
        let core = Core::new(contract());
        let driver = Arc::clone(&core);
        tokio::spawn(async move {
            let first = driver.next(&good_hello()).await.expect("a command");
            let sent = command(&first);
            driver
                .next(&buffa::Message::encode_to_vec(&pb::Report {
                    id: sent.id,
                    ..pb::Report::default()
                }))
                .await;
        });
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    #[should_panic(expected = "lost a command")]
    async fn a_command_the_foreign_side_never_answers_fails_the_step() {
        let core = Core::with_report_timeout(contract(), std::time::Duration::from_millis(30));
        let driver = Arc::clone(&core);
        tokio::spawn(async move {
            let _ = driver.next(&good_hello()).await;
        });
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    #[should_panic(expected = "cannot run")]
    async fn a_lane_whose_dispatch_is_stale_cannot_run() {
        let core = Core::new(contract());
        let _ = core
            .next(&crate::pump::fixtures::hello("kotlin", &["stale"], &[]))
            .await;
        let _ = lane_over(&core).gc().await;
    }

    #[tokio::test]
    async fn opening_a_client_registers_its_host_and_reads_the_client_id() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| pb::report::Outcome::Kept(12));
        let lane = lane_over(&core);
        let id = lane
            .open("WidgetsClient", "http://x", CallEnv::anonymous(), vec![3])
            .await
            .expect("opens");
        assert_eq!(id, 12);
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Open(open)) = &seen[0].op else {
            panic!("not an open");
        };
        assert_eq!(
            (
                open.client.as_str(),
                open.base_url.as_deref(),
                open.host,
                open.options.as_slice()
            ),
            ("WidgetsClient", Some("http://x"), 1, &[3][..])
        );
        assert!(core.host(open.host).is_some());
    }

    #[tokio::test]
    async fn a_forgotten_client_and_its_object_are_dropped_and_their_host_with_them() {
        let core = Core::new(contract());
        let seen = foreign(&core, |command| match &command.op {
            Some(pb::command::Op::Open(_)) => pb::report::Outcome::Kept(7),
            Some(pb::command::Op::Call(_)) => pb::report::Outcome::Kept(8),
            _ => unit(),
        });
        let lane = lane_over(&core);
        let client = lane
            .open("Widgets", "http://x", CallEnv::anonymous(), Vec::new())
            .await
            .expect("opens");
        lane.call(client, "a__get", Vec::new(), CallCtx::default())
            .await;
        let host = {
            let seen = seen.lock().expect("lock");
            let Some(pb::command::Op::Open(open)) = &seen[0].op else {
                panic!("not an open");
            };
            open.host
        };
        lane.forget(client);
        forgotten(|| seen.lock().expect("lock").len() == 3).await;
        assert!(core.host(host).is_some(), "the object keeps it");
        lane.forget(8);
        forgotten(|| core.host(host).is_none()).await;
        assert_eq!(core.handle_shape(8), None);
        let seen = seen.lock().expect("lock");
        let Some(pb::command::Op::Handle(dropped)) = &seen[2].op else {
            panic!("not a handle op");
        };
        assert_eq!(
            (dropped.handle, dropped.kind.as_known()),
            (7, Some(pb::handle_op::Kind::KIND_DROP))
        );
    }

    #[tokio::test]
    async fn forgetting_after_the_run_finished_sends_nothing() {
        let core = Core::new(contract());
        core.finish(0);
        core.hold(7, 1);
        lane_over(&core).forget(7);
    }

    #[tokio::test]
    async fn a_forget_the_lane_does_not_answer_with_a_unit_ends_the_run() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| failed(&Error::internal("not released")));
        lane_over(&core).forget(7);
        forgotten(|| core.ended().is_some()).await;
        let why = core.ended().expect("ended");
        assert!(why.contains("forgetting id 7"), "{why}");
    }

    /// Waits until `done`.
    async fn forgotten(done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("never forgotten");
    }

    #[tokio::test]
    async fn opening_a_client_can_be_refused_with_a_typed_error() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| failed(&Error::invalid_argument("bad")));
        let error = lane_over(&core)
            .open("WidgetsClient", "x", CallEnv::anonymous(), Vec::new())
            .await
            .expect_err("refused");
        assert_eq!(error.code, Error::invalid_argument("bad").code);
    }

    #[tokio::test]
    #[should_panic(expected = "lacks idiom open NopeClient")]
    async fn opening_a_client_the_lane_lacks_is_red() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "open NopeClient".to_owned(),
                ..pb::Unsupported::default()
            }))
        });
        let _ = lane_over(&core)
            .open("NopeClient", "x", CallEnv::anonymous(), Vec::new())
            .await;
    }

    #[tokio::test]
    #[should_panic(expected = "did not open client")]
    async fn opening_a_client_answered_with_a_unit_is_red() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| unit());
        let _ = lane_over(&core)
            .open("WidgetsClient", "x", CallEnv::anonymous(), Vec::new())
            .await;
    }

    #[tokio::test]
    #[should_panic(expected = "does not decode")]
    async fn opening_a_client_refused_with_an_unreadable_error_is_red() {
        let core = Core::new(contract());
        unreadable_failure(&core);
        let _ = lane_over(&core)
            .open("WidgetsClient", "x", CallEnv::anonymous(), Vec::new())
            .await;
    }

    fn opened_sdk() -> pb::report::Outcome {
        pb::report::Outcome::OpenedSdk(Box::new(pb::OpenedSdk {
            clients: vec![
                pb::OpenedClient {
                    client: "NumbersClient".to_owned(),
                    id: 4,
                    ..pb::OpenedClient::default()
                },
                pb::OpenedClient {
                    client: "WidgetsClient".to_owned(),
                    id: 5,
                    ..pb::OpenedClient::default()
                },
            ],
            ..pb::OpenedSdk::default()
        }))
    }

    #[tokio::test]
    async fn opening_an_sdk_sends_one_open_with_or_without_a_base_and_reads_every_client() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| opened_sdk());
        let lane = lane_over(&core);
        let with = lane
            .open_sdk("ApiBonesSdk", Some("http://x"), CallEnv::anonymous())
            .await
            .expect("opens");
        let without = lane
            .open_sdk("ApiBonesSdk", None, CallEnv::anonymous())
            .await
            .expect("opens");
        let expected = [
            ("NumbersClient".to_owned(), 4),
            ("WidgetsClient".to_owned(), 5),
        ];
        assert_eq!(with, expected);
        assert_eq!(without, expected);
        let seen = seen.lock().expect("lock");
        let bases: Vec<_> = seen
            .iter()
            .map(|sent| match &sent.op {
                Some(pb::command::Op::Open(open)) => {
                    (open.client.as_str(), open.base_url.as_deref())
                }
                _ => panic!("not an open"),
            })
            .collect();
        assert_eq!(
            bases,
            [("ApiBonesSdk", Some("http://x")), ("ApiBonesSdk", None)]
        );
    }

    #[tokio::test]
    async fn opening_an_sdk_can_be_refused_with_a_typed_error() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            failed(&Error::invalid_argument("no page origin; pass baseUrl"))
        });
        let error = lane_over(&core)
            .open_sdk("ApiBonesSdk", None, CallEnv::anonymous())
            .await
            .expect_err("refused");
        assert_eq!(
            error.code,
            Error::invalid_argument("no page origin; pass baseUrl").code
        );
    }

    #[tokio::test]
    #[should_panic(expected = "lacks idiom open ApiBonesSdk without a base address")]
    async fn opening_an_sdk_the_lane_cannot_open_without_a_base_is_red() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| {
            pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "open ApiBonesSdk without a base address".to_owned(),
                ..pb::Unsupported::default()
            }))
        });
        let _ = lane_over(&core)
            .open_sdk("ApiBonesSdk", None, CallEnv::anonymous())
            .await;
    }

    #[tokio::test]
    #[should_panic(expected = "did not open client ApiBonesSdk")]
    async fn opening_an_sdk_answered_with_a_unit_is_red() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| unit());
        let _ = lane_over(&core)
            .open_sdk("ApiBonesSdk", None, CallEnv::anonymous())
            .await;
    }

    /// The hello of a foreign side that formats and loads catalogs itself.
    fn catalog_hello() -> Vec<u8> {
        buffa::Message::encode_to_vec(&pb::Report {
            outcome: Some(pb::report::Outcome::Hello(Box::new(
                catalog_advertising_hello(),
            ))),
            ..pb::Report::default()
        })
    }

    /// The catalog operation a command carries.
    fn catalog_op(sent: &pb::Command) -> Option<&pb::catalog::Op> {
        let Some(pb::command::Op::Catalog(catalog)) = &sent.op else {
            panic!("not a catalog command");
        };
        catalog.op.as_ref()
    }

    /// The catalog operation of the first command a foreign side was sent.
    fn first_catalog_op(seen: &Mutex<Vec<pb::Command>>) -> pb::catalog::Op {
        let seen = seen.lock().expect("lock");
        catalog_op(&seen[0]).cloned().expect("a catalog operation")
    }

    fn render_op() -> CatalogOp {
        CatalogOp::Render {
            call_error: vec![4, 2],
            locale: "fr".to_owned(),
            time_zone: Some("Europe/Paris".to_owned()),
            load_first: true,
        }
    }

    fn refusal_rule(value: &LaneValue) -> String {
        let LaneValue::Ok(bytes) = value else {
            panic!("not an ok: {value:?}");
        };
        let result = boundary::FormatResult::decode_from_slice(bytes).expect("a format result");
        match result.outcome {
            Some(boundary::format_result::Outcome::RefusedRule(rule)) => rule,
            other => panic!("not a refusal: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_render_and_a_load_are_counted_as_their_idioms_and_the_imports_are_not() {
        let core = Core::new(contract());
        let _seen = foreign_saying(&core, catalog_hello(), |sent| match catalog_op(sent) {
            Some(pb::catalog::Op::Chunks(_)) => pb::report::Outcome::ChunkImports(Box::default()),
            _ => unit(),
        });
        let lane = lane_over(&core);
        let before = census::global().count();
        step::set("When the viewer renders a refusal");
        let _ = lane.catalog(render_op()).await;
        let after_render = census::global().count();
        assert_eq!(after_render.commands - before.commands, 1);
        assert_eq!(after_render.reported - before.reported, 1);
        let load = CatalogOp::Load {
            locale: "fr".to_owned(),
        };
        let _ = lane.catalog(load).await;
        let after_load = census::global().count();
        assert_eq!(after_load.commands - after_render.commands, 1);
        assert_eq!(after_load.reported - after_render.reported, 1);
        let _ = lane.catalog(CatalogOp::Chunks).await;
        assert_eq!(census::global().count(), after_load);
    }

    #[tokio::test]
    async fn a_dispatcher_that_says_no_catalogs_formats_in_the_core_and_is_sent_nothing() {
        let core = Core::new(contract());
        let seen = foreign(&core, |_| unit());
        let lane = lane_over(&core);
        assert_eq!(lane.catalog(render_op()).await, None);
        assert_eq!(lane.catalog(CatalogOp::Chunks).await, None);
        assert!(seen.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn a_render_carries_its_error_locale_zone_and_load_rule_and_returns_the_formatted_bytes()
    {
        let core = Core::new(contract());
        let seen = foreign_saying(&core, catalog_hello(), |_| {
            pb::report::Outcome::Ok(vec![7, 7])
        });
        let value = lane_over(&core).catalog(render_op()).await;
        assert_eq!(value, Some(LaneValue::Ok(vec![7, 7])));
        let pb::catalog::Op::Render(render) = first_catalog_op(&seen) else {
            panic!("not a render");
        };
        assert_eq!(render.call_error, vec![4, 2]);
        assert_eq!(render.locale, "fr");
        assert_eq!(render.time_zone.as_deref(), Some("Europe/Paris"));
        assert!(render.load_first);
    }

    #[tokio::test]
    async fn a_render_without_a_zone_names_none() {
        let core = Core::new(contract());
        let seen = foreign_saying(&core, catalog_hello(), |_| {
            pb::report::Outcome::Ok(Vec::new())
        });
        let render = CatalogOp::Render {
            call_error: Vec::new(),
            locale: "de".to_owned(),
            time_zone: None,
            load_first: false,
        };
        let _ = lane_over(&core).catalog(render).await;
        let pb::catalog::Op::Render(render) = first_catalog_op(&seen) else {
            panic!("not a render");
        };
        assert_eq!(
            (render.time_zone.as_ref(), render.load_first),
            (None, false)
        );
    }

    #[tokio::test]
    async fn a_refusal_of_the_formatter_is_the_format_result_of_its_rule() {
        let core = Core::new(contract());
        let _seen = foreign_saying(&core, catalog_hello(), |_| {
            pb::report::Outcome::FormatRefused(Box::new(pb::FormatRefused {
                rule: "unknown_time_zone".to_owned(),
                message: "no such zone".to_owned(),
                ..pb::FormatRefused::default()
            }))
        });
        let value = lane_over(&core)
            .catalog(render_op())
            .await
            .expect("answered");
        assert_eq!(refusal_rule(&value), "unknown_time_zone");
    }

    #[tokio::test]
    async fn a_load_is_a_unit_and_the_chunk_imports_come_back_encoded() {
        let core = Core::new(contract());
        let seen = foreign_saying(&core, catalog_hello(), |sent| match catalog_op(sent) {
            Some(pb::catalog::Op::Chunks(_)) => {
                pb::report::Outcome::ChunkImports(Box::new(pb::ChunkImports {
                    imported: [("bones/fr".to_owned(), 1)].into_iter().collect(),
                    ..pb::ChunkImports::default()
                }))
            }
            _ => unit(),
        });
        let lane = lane_over(&core);
        let load = CatalogOp::Load {
            locale: "fr".to_owned(),
        };
        assert_eq!(lane.catalog(load).await, Some(LaneValue::Unit));
        let Some(LaneValue::Ok(bytes)) = lane.catalog(CatalogOp::Chunks).await else {
            panic!("not the encoded imports");
        };
        let imports = pb::ChunkImports::decode_from_slice(&bytes).expect("imports");
        assert_eq!(imports.imported.get("bones/fr"), Some(&1));
        assert_eq!(imports.imported.len(), 1);
        let pb::catalog::Op::Load(load) = first_catalog_op(&seen) else {
            panic!("not a load");
        };
        assert_eq!(load.locale, "fr");
    }

    #[tokio::test]
    async fn a_catalog_command_the_dispatcher_lacks_or_fails_is_the_seams_unsupported_or_error() {
        let core = Core::new(contract());
        let _seen = foreign_saying(&core, catalog_hello(), |sent| match catalog_op(sent) {
            Some(pb::catalog::Op::Load(_)) => failed(&Error::internal("no chunk")),
            _ => pb::report::Outcome::Unsupported(Box::new(pb::Unsupported {
                idiom: "catalog.render".to_owned(),
                ..pb::Unsupported::default()
            })),
        });
        let lane = lane_over(&core);
        assert_eq!(
            lane.catalog(render_op()).await,
            Some(LaneValue::Unsupported("catalog.render".to_owned()))
        );
        let load = CatalogOp::Load {
            locale: "fr".to_owned(),
        };
        let Some(LaneValue::Error(error)) = lane.catalog(load).await else {
            panic!("not an error");
        };
        assert_eq!(error, Error::internal("no chunk"));
    }

    #[tokio::test]
    #[should_panic(expected = "answered a command with")]
    async fn a_chunk_report_that_answers_a_call_fails_the_step() {
        let core = Core::new(contract());
        let _seen = foreign(&core, |_| pb::report::Outcome::ChunkImports(Box::default()));
        let _ = lane_over(&core).gc().await;
    }
}

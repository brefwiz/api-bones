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
use api_bones_sdk::lane::{CallCtx, HandleOp, Lane, LaneValue};
use async_trait::async_trait;
use buffa::Message as _;
use tokio::runtime::Handle;

use crate::census::{self, Subject, Ticket};
use crate::host::LaneHost;
use crate::pump::{Core, Shape};
use crate::step;
use crate::wire::{CallError, pb};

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
        if let Err(lost) = self.core.ready().await {
            panic!("lane {} cannot run: {lost}", self.core.name());
        }
        census::sent();
        match self.core.send(op).await {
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
        self.report(pb::command::Op::Open(Box::new(pb::Open {
            client: client.to_owned(),
            base_url,
            host,
            options,
            ..pb::Open::default()
        })))
        .await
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
            Outcome::Crash(crash) => {
                panic!("lane {lane} crashed: {}\n{}", crash.message, crash.stack)
            }
            other @ (Outcome::Hello(_) | Outcome::Pull(_) | Outcome::OpenedSdk(_)) => {
                panic!("lane {lane} answered a command with {other:?}")
            }
        };
        for ticket in tickets {
            ticket.report();
        }
        value
    }
}

/// What a call to `export` of `shape` exercises: the export and its shape's
/// idiom.
fn call_subjects(export: &str, shape: Option<Shape>) -> Vec<Subject> {
    shape
        .into_iter()
        .flat_map(|shape| {
            [
                Subject::Export(export.to_owned()),
                Subject::Idiom(shape.idiom()),
            ]
        })
        .collect()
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
    }
}

fn wire_ctx(ctx: &CallCtx) -> pb::CallCtx {
    pb::CallCtx {
        traceparent: ctx.traceparent.clone().unwrap_or_default(),
        tracestate: ctx.tracestate.clone().unwrap_or_default(),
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
        let shape = self.core.contract().shape(export);
        let tickets = self.record(call_subjects(export, shape));
        let outcome = self
            .report(pb::command::Op::Call(Box::new(pb::Call {
                client,
                export: export.to_owned(),
                args,
                ctx: Some(wire_ctx(&ctx)).into(),
                ..pb::Call::default()
            })))
            .await;
        self.value(outcome, shape, tickets)
    }

    async fn handle(&self, handle: u64, op: HandleOp) -> LaneValue {
        use pb::handle_op::Kind;
        let (kind, arg) = match op {
            HandleOp::Next => (Kind::NEXT, 0),
            HandleOp::Cancel => (Kind::CANCEL, 0),
            HandleOp::Span => (Kind::SPAN, 0),
            HandleOp::Drop => (Kind::DROP, 0),
            HandleOp::Prefetch(pages) => (Kind::PREFETCH, u32::from(pages)),
            HandleOp::FirstPage => (Kind::FIRST_PAGE, 0),
        };
        let idiom = handle_idiom(op, self.core.handle_shape(handle));
        let tickets = self.record([Subject::Idiom(idiom)]);
        let outcome = self
            .report(pb::command::Op::Handle(Box::new(pb::HandleOp {
                handle,
                kind: kind.into(),
                arg,
                ..pb::HandleOp::default()
            })))
            .await;
        let value = self.value(outcome, None, tickets);
        if matches!(op, HandleOp::Drop) {
            self.core.forget_handle(handle);
        }
        value
    }

    async fn gc(&self) -> LaneValue {
        let tickets = self.record([Subject::Idiom("gc")]);
        let outcome = self.report(pb::command::Op::Gc(Box::default())).await;
        self.value(outcome, None, tickets)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use api_bones_sdk::__private::encode_call_error;

    use super::*;
    use crate::census::IDIOMS;
    use crate::pump::fixtures::{answer, command, contract, good_hello, pull};

    /// A foreign side that answers every command with what `answers` says.
    fn foreign(
        core: &Arc<Core>,
        answers: impl Fn(&pb::Command) -> pb::report::Outcome + Send + Sync + 'static,
    ) -> Arc<Mutex<Vec<pb::Command>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let core = Arc::clone(core);
        let answers = Arc::new(answers);
        tokio::spawn(async move {
            let mut report = good_hello();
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
            prefetch: Some(2),
        }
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
    async fn a_list_call_returns_a_handle_whose_reads_are_counted_as_list_reads() {
        let core = Core::new(contract());
        let seen = foreign(&core, |sent| match &sent.op {
            Some(pb::command::Op::Call(_)) => pb::report::Outcome::Kept(41),
            Some(pb::command::Op::Handle(op)) => match op.kind.as_known() {
                Some(pb::handle_op::Kind::NEXT | pb::handle_op::Kind::FIRST_PAGE) => {
                    pb::report::Outcome::Item(Box::new(pb::Item {
                        value: Some(vec![5]),
                        ..pb::Item::default()
                    }))
                }
                Some(pb::handle_op::Kind::SPAN) => pb::report::Outcome::Span(Box::new(pb::Span {
                    id: Some("s1".to_owned()),
                    ..pb::Span::default()
                })),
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
                (41, Some(pb::handle_op::Kind::NEXT), 0),
                (41, Some(pb::handle_op::Kind::SPAN), 0),
                (41, Some(pb::handle_op::Kind::PREFETCH), 3),
                (41, Some(pb::handle_op::Kind::FIRST_PAGE), 0),
                (41, Some(pb::handle_op::Kind::CANCEL), 0),
                (41, Some(pb::handle_op::Kind::DROP), 0),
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
        assert_eq!(call_subjects("nope", None), [] as [Subject; 0]);
        let list = Some(Shape::List);
        assert_eq!(handle_idiom(HandleOp::Prefetch(2), list), "prefetch");
        assert_eq!(handle_idiom(HandleOp::FirstPage, list), "first_page");
        assert_eq!(handle_idiom(HandleOp::Next, list), "list");
        assert_eq!(handle_idiom(HandleOp::Next, None), "await");
        assert_eq!(handle_idiom(HandleOp::Cancel, list), "cancel");
        assert_eq!(handle_idiom(HandleOp::Span, list), "span");
        assert_eq!(handle_idiom(HandleOp::Drop, list), "drop");
        for idiom in ["prefetch", "first_page"] {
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
}

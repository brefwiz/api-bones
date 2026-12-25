// SPDX-License-Identifier: MIT
//! The lane of a raw client: every send of the batch engine runs under the
//! call helper, which owns the credential, the retries and the deadline.

use std::sync::Arc;

use api_bones::connect::{Idempotency, retries_for};
use api_bones_batch::{Identity, Joined, Lane, QueueKey, Rpc, SendFn};
use api_bones_rt::{BoxFuture, MaybeSend};
use connectrpc::ConnectError;

use super::{RawResponse, Sending};
use crate::call::abort::AbortFlag;
use crate::call::attempt::Attempt;
use crate::call::identity::WalkGuard;
use crate::call::run::{Expects, Plan};
use crate::call::{Call, LatestAttempt};

/// Sends for the engine under the call helper. It holds nothing: each caller
/// brings its own calls.
pub(super) struct CallLane;

/// The caller a [`CallLane`] sends for.
#[derive(Clone)]
pub(super) struct CallCaller {
    /// The call of the single RPC; none for a caller of batches alone.
    single: Option<(Arc<Call>, Idempotency)>,
    /// The call of the batch RPC.
    batch: (Arc<Call>, Idempotency),
    /// The identity every request is made as.
    pub(super) walk: Arc<WalkGuard>,
    joined: Arc<Joined>,
}

impl CallCaller {
    /// A caller of one merged Get: the single RPC when it travels alone, the
    /// batch RPC when others join it.
    pub(super) fn merging(
        single: (Call, Idempotency),
        batch: (Call, Idempotency),
        walk: WalkGuard,
        joined: Joined,
    ) -> Self {
        Self {
            single: Some((Arc::new(single.0), single.1)),
            batch: (Arc::new(batch.0), batch.1),
            walk: Arc::new(walk),
            joined: Arc::new(joined),
        }
    }

    /// A caller of batch requests alone, as the identity `walk` captures.
    pub(super) fn batching(call: Call, idempotency: Idempotency, walk: Arc<WalkGuard>) -> Self {
        Self {
            single: None,
            batch: (Arc::new(call), idempotency),
            walk,
            // It joins no window, and a client is one identity: one queue.
            joined: Arc::new(Joined {
                headers: [0; 32],
                identity: Identity::default(),
                queue: QueueKey::default(),
            }),
        }
    }
}

/// `sending` once, as the single RPC of a Get that joins no window.
pub(super) async fn send_once(
    call: &Call,
    idempotency: Idempotency,
    walk: &WalkGuard,
    sending: Sending,
) -> Result<RawResponse, ConnectError> {
    let abort = call.abort.as_ref();
    under_call(call, idempotency, false, walk, abort, move |attempt| {
        let sending = sending.clone();
        async move { sending.unary(attempt).await }
    })
    .await
}

/// `send` under the call helper, as the identity of `walk`.
async fn under_call<T, F, Fut>(
    call: &Call,
    idempotency: Idempotency,
    batch: bool,
    walk: &WalkGuard,
    abort: Option<&AbortFlag>,
    send: F,
) -> Result<T, ConnectError>
where
    F: FnMut(Attempt) -> Fut,
    Fut: Future<Output = Result<T, ConnectError>>,
{
    let latest = LatestAttempt::default();
    Plan {
        env: &call.env,
        route: call.route,
        parent: &call.ctx,
        deadline: call.deadline,
        retries: retries_for(idempotency),
        idempotency,
        batch,
        expects: Expects::Response,
        whole: call.whole,
        record: true,
        abort,
        walk: Some(walk),
        latest: &latest,
    }
    .run(send)
    .await
}

impl Lane for CallLane {
    type Attempt = Attempt;
    type Caller = CallCaller;

    fn joined(&self, caller: &CallCaller) -> Joined {
        Joined::clone(&caller.joined)
    }

    // `ready` is the default: the call helper checks the identity before each
    // send.

    fn run<'a, T: MaybeSend + 'a>(
        &'a self,
        caller: &'a CallCaller,
        rpc: Rpc,
        send: SendFn<'a, T, Attempt>,
    ) -> BoxFuture<'a, Result<T, ConnectError>> {
        Box::pin(async move {
            let (call, idempotency) = match rpc {
                Rpc::Batch => &caller.batch,
                Rpc::Single => caller
                    .single
                    .as_ref()
                    .ok_or_else(|| ConnectError::internal("the caller names no single RPC"))?,
            };
            // No abort here: the caller's guard drops the whole send.
            under_call(
                call,
                *idempotency,
                rpc == Rpc::Batch,
                &caller.walk,
                None,
                send,
            )
            .await
        })
    }
}

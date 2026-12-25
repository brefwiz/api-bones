// SPDX-License-Identifier: MIT
//! Single Gets of one tick, merged into one batch request.
//!
//! The windows, the flush and the admission are the batch engine's own, as for
//! a generated client: one engine, two lanes. Here a Get is the request's
//! bytes, and its credential, retries and deadline are the call helper's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use api_bones::connect::Idempotency;
use api_bones_batch::{
    Boxed, Coalescer, CredentialSource, GetPlan, HeaderPair, Joined, MAX_ITEMS, QueueKey, SingleFn,
    Wire, header_hash,
};
use bytes::Bytes;
use connectrpc::ConnectError;

use super::batch::{Answers, BatchShape, RawTemplate, batch_fn};
use super::lane::{CallCaller, CallLane, send_once};
use super::{RawClient, RawCodec, RawOptions, Sending, split};
use crate::call::attempt::Attempt;
use crate::call::{identity, run};
use crate::error::Error;

/// The field numbers single Gets are merged by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MergeShape {
    /// The single request's id.
    pub request_id: u32,
    /// The batch method's fields; its `result_key` is required and its item is
    /// the single response.
    pub batch: BatchShape,
    /// Every other field of the single request, as pairs of its number there
    /// and in the batch request.
    pub carried: Vec<(u32, u32)>,
}

/// One Get as the engine holds it: its id, and what to send it with.
#[derive(Clone)]
struct RawGet {
    id: String,
    /// The single request without its id.
    rest: Bytes,
    single: Sending,
    /// The batch request that carries the single request's other fields.
    many: RawTemplate,
    /// The single request's id field.
    request_id: u32,
}

async fn send_single(get: RawGet, attempt: Attempt) -> Result<Bytes, ConnectError> {
    let mut request = get.rest.to_vec();
    split::put_delimited(&mut request, get.request_id, get.id.as_bytes());
    let mut sending = get.single;
    sending.body = request.into();
    Ok(sending.unary(attempt).await?.body)
}

/// The size the engine counts for a batch request of `template` bytes without
/// an id. The engine counts a one-byte tag for each id, so what a longer tag of
/// `field` adds to a full request is counted here.
fn counted(template: usize, field: u32) -> usize {
    template + MAX_ITEMS * (split::tag_len(field) - 1)
}

type RawCoalescer = Coalescer<RawGet, RawTemplate, Bytes, CallLane>;

/// The single procedure, the batch procedure and the shape of merged Gets.
type Method = (&'static str, &'static str, MergeShape);

/// The coalescers of one client, shared by its clones.
#[derive(Clone, Default)]
pub(super) struct Coalescers(Arc<Mutex<HashMap<Method, Arc<RawCoalescer>>>>);

impl std::fmt::Debug for Coalescers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Coalescers")
    }
}

impl Coalescers {
    /// The coalescer of `method`, sending through `wire`.
    fn of(&self, method: Method, wire: &Arc<Wire<CallLane>>) -> Arc<RawCoalescer> {
        let (single_method, batch_method, _) = method;
        let mut coalescers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let coalescer = coalescers.entry(method).or_insert_with(|| {
            let single: SingleFn<RawGet, Bytes, Attempt> =
                Arc::new(|get: RawGet, attempt: Attempt| -> Boxed<_> {
                    Box::pin(send_single(get, attempt))
                });
            let plan = GetPlan {
                single_method: single_method.trim_start_matches('/'),
                batch_method: batch_method.trim_start_matches('/'),
                single,
                batch: batch_fn(),
                id_of: |get: &RawGet| get.id.clone(),
                set_id: |get: &mut RawGet, id: &str| id.clone_into(&mut get.id),
                encode_cleared: |get: &RawGet| get.rest.to_vec(),
                to_template: |get: &RawGet| get.many.clone(),
                template_bytes: |many: &RawTemplate| counted(many.template.len(), many.field),
            };
            Arc::new(Coalescer::new(plan, Arc::clone(wire)))
        });
        Arc::clone(coalescer)
    }
}

/// Every header two Gets must share to be sent together, hashed: a window holds
/// no secret.
fn shared_headers(
    credential: &[HeaderPair],
    single: &Sending,
    batch: &Sending,
    protocol: u8,
    timeout: Option<Duration>,
) -> [u8; 32] {
    let mut pairs: Vec<HeaderPair> = credential
        .iter()
        .map(|(name, value)| (format!("credential/{name}"), value.clone()))
        .collect();
    for (role, sending) in [("single", single), ("batch", batch)] {
        pairs.extend(
            sending
                .headers
                .iter()
                .map(|(name, value)| (format!("{role}/{name}"), value.as_bytes().to_vec())),
        );
    }
    pairs.push(("protocol".to_owned(), vec![protocol]));
    if let Some(timeout) = timeout {
        let nanos = timeout.as_nanos().to_be_bytes().to_vec();
        pairs.push(("timeout".to_owned(), nanos));
    }
    header_hash(&pairs)
}

impl RawClient {
    /// The single response to `body`, asked together with the Gets of this
    /// tick that differ from it in their id alone. `single` names the Get and
    /// `batch` the method that answers several. A call that is not stated free
    /// of side effects, whose credential cannot be read, or that states a host
    /// `fetch` of its own, is sent alone. A caller that gives up leaves the
    /// others' request running.
    ///
    /// # Errors
    /// The error the single Get would raise, or its batch request's failure;
    /// `resource_exhausted` when too many requests of this client wait;
    /// `invalid_argument` for a JSON codec, a shape without a result key, an id
    /// that is not a string, or a request field the shape does not carry.
    pub async fn merged(
        &self,
        single: &[u8],
        batch: &[u8],
        body: Bytes,
        shape: MergeShape,
        options: RawOptions,
    ) -> Result<Bytes, Error> {
        if options.codec != RawCodec::Proto || shape.batch.result_key.is_none() {
            return Err(Error::invalid_argument(
                "raw Gets are merged in proto, by a result key",
            ));
        }
        let refused = |_| Error::invalid_argument("the request is not a protobuf message");
        let id = split::last(&body, shape.request_id)
            .map_err(refused)?
            .unwrap_or_default();
        let id = String::from_utf8(id.into())
            .map_err(|_| Error::invalid_argument("an id is not a string"))?;
        let rest = split::without(&body, &[shape.request_id]).map_err(refused)?;
        let rest = Bytes::from(rest);
        let template = split::carried(&rest, &shape.carried)
            .map_err(refused)?
            .ok_or_else(|| Error::invalid_argument("a request field is not carried"))?;
        let (timeout, protocol) = (options.timeout, options.protocol as u8);
        let (mut call, idempotency, sending) = self.planned(single, body, options.clone())?;
        let (mut many_call, many_idempotency, many) = self.planned(batch, Bytes::new(), options)?;
        let source: &dyn CredentialSource = &*call.env.credentials;
        let (walk, credential) = identity::start_as(source).await;
        // Two host `fetch` functions cannot be told apart by a key.
        #[cfg(target_arch = "wasm32")]
        let ambient = sending.fetch.is_none();
        #[cfg(not(target_arch = "wasm32"))]
        let ambient = true;
        let mergeable = ambient && idempotency == Idempotency::NoSideEffects;
        let Some(credential) = credential.filter(|_| mergeable) else {
            return send_once(&call, idempotency, &walk, sending)
                .await
                .map(|answer| answer.body)
                .map_err(Error::from);
        };
        let joined = Joined {
            headers: shared_headers(&credential.headers, &sending, &many, protocol, timeout),
            identity: credential.identity,
            // A client is one identity: it has one queue.
            queue: QueueKey::default(),
        };
        let deadline = call.deadline;
        // The send answers every caller: one caller's abort only detaches it.
        let abort = call.abort.take();
        many_call.abort = None;
        let method = (sending.procedure, many.procedure, shape);
        let shape = &method.2;
        let get = RawGet {
            id,
            rest,
            request_id: shape.request_id,
            many: RawTemplate {
                sending: many,
                template: template.into(),
                field: shape.batch.request_elements,
                answers: Answers::Results(shape.batch),
            },
            single: sending,
        };
        let caller = CallCaller::merging(
            (call, idempotency),
            (many_call, many_idempotency),
            walk,
            joined,
        );
        let coalescer = self.coalescers.of(method, &self.wire);
        run::guarded(deadline, abort.as_ref(), coalescer.get_as(get, caller))
            .await
            .map_err(Error::from)
    }
}

#[cfg(test)]
mod tests {
    use api_bones_batch::delimited_bytes;

    use super::*;

    #[test]
    fn a_get_with_a_field_16_id_stays_under_the_byte_limit() {
        let ids: Vec<String> = (0..MAX_ITEMS).map(|n| format!("w-{n}")).collect();
        let mut request = Vec::new();
        for id in &ids {
            split::put_delimited(&mut request, 16, id.as_bytes());
        }
        // As the engine counts a window: the template, then a one-byte tag each.
        let each = ids.iter().map(|id| delimited_bytes(1, id.len()));
        assert_eq!(counted(0, 16) + each.sum::<usize>(), request.len());
    }
}

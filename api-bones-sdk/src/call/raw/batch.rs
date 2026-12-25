// SPDX-License-Identifier: MIT
//! A raw batch: the elements of one repeated field, split into requests under
//! the platform's limits, one outcome per element.

use std::sync::Arc;

use api_bones::connect::{ERROR_INFO_TYPE, VALIDATION_FAILURE_TYPE};
use api_bones_batch::{BatchFn, Boxed, Explicit, WireResults, delimited_bytes, response_mismatch};
use api_bones_rt::MaybeSend;
use buffa::Message as _;
use bytes::Bytes;
use connectrpc::{ConnectError, ErrorCode, ErrorDetail};

use super::group::{GroupShape, groups};
use super::lane::CallCaller;
use super::{RawClient, RawCodec, RawOptions, Sending, split};
use crate::boundary::{bones, call_error, pb};
use crate::call::attempt::Attempt;
use crate::call::run;
use crate::error::Error;

/// The field numbers a raw batch splits and reads by, from the method's own
/// messages. The fields of `bones.v1.ItemError` are the platform's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BatchShape {
    /// The request's repeated field: ids, or item messages.
    pub request_elements: u32,
    /// The response's repeated result message, one per element sent.
    pub response_results: u32,
    /// The result's key, which must echo the id at its position. `Some` marks
    /// the elements as ids, sent once each; `None` marks them as items, each
    /// sent and answered at its own position.
    pub result_key: Option<u32>,
    /// The result's item.
    pub result_item: u32,
    /// The result's `bones.v1.ItemError`.
    pub result_error: u32,
}

/// What a batch request is built from and its answer read by.
#[derive(Clone)]
pub(super) struct RawTemplate {
    pub(super) sending: Sending,
    /// The request with no element.
    pub(super) template: Bytes,
    /// The request's repeated field.
    pub(super) field: u32,
    pub(super) answers: Answers,
}

/// How a batch response answers the elements sent for it.
#[derive(Clone)]
pub(super) enum Answers {
    Results(BatchShape),
    Groups(Arc<GroupShape>),
}

/// One outcome per element of an answered request, or why the answer is none.
pub(super) type Answered = Result<Vec<Result<Bytes, ConnectError>>, ConnectError>;

/// `elements` in one request, each paired with its outcome.
async fn send_elements<K: AsRef<[u8]> + Clone>(
    template: RawTemplate,
    elements: Vec<K>,
    attempt: Attempt,
) -> Result<WireResults<K, Bytes>, ConnectError> {
    let mut request = template.template.to_vec();
    for element in &elements {
        split::put_delimited(&mut request, template.field, element.as_ref());
    }
    let mut sending = template.sending;
    sending.body = request.into();
    let body = sending.unary(attempt).await?.body;
    let outcomes = match &template.answers {
        Answers::Results(shape) => results(&body, *shape, &elements),
        Answers::Groups(shape) => groups(&body, shape, &elements),
    }?;
    Ok(elements.into_iter().zip(outcomes).collect())
}

/// [`send_elements`] as the engine calls it.
pub(super) fn batch_fn<K>() -> BatchFn<RawTemplate, K, Bytes, Attempt>
where
    K: AsRef<[u8]> + Clone + MaybeSend + 'static,
{
    Arc::new(
        |template: RawTemplate, elements: Vec<K>, attempt: Attempt| -> Boxed<_> {
            Box::pin(send_elements(template, elements, attempt))
        },
    )
}

/// An encoded `bones.v1.ItemError` as the failure a single call would raise.
/// The outer error is an encoding that cannot be read.
pub(super) fn item_error(encoded: &Bytes) -> Result<ConnectError, ConnectError> {
    let unread = |_| response_mismatch();
    let text = |number| -> Result<String, ConnectError> {
        let held = split::last(encoded, number).map_err(unread)?;
        String::from_utf8(held.unwrap_or_default().into()).map_err(|_| response_mismatch())
    };
    let code = text(1)?.parse().unwrap_or(ErrorCode::Unknown);
    let mut failure = ConnectError::new(code, text(2)?);
    if let Some(info) = split::merged(encoded, 3).map_err(unread)? {
        let info = bones::ErrorInfo::decode_from_slice(&info).map_err(|_| response_mismatch())?;
        failure = failure.with_detail(ErrorDetail::from_message(ERROR_INFO_TYPE, &info));
    }
    for violation in split::repeated(encoded, 4).map_err(unread)? {
        let violation = bones::ValidationFailure::decode_from_slice(&violation)
            .map_err(|_| response_mismatch())?;
        let detail = ErrorDetail::from_message(VALIDATION_FAILURE_TYPE, &violation);
        failure = failure.with_detail(detail);
    }
    Ok(failure)
}

/// The outcomes of one answered chunk; a result count or key that does not
/// match what was sent refuses the whole chunk.
fn results<K: AsRef<[u8]>>(body: &Bytes, shape: BatchShape, sent: &[K]) -> Answered {
    let unread = |_| response_mismatch();
    let results = split::repeated(body, shape.response_results).map_err(unread)?;
    if results.len() != sent.len() {
        return Err(response_mismatch());
    }
    results
        .iter()
        .zip(sent)
        .map(|(result, element)| {
            if let Some(key) = shape.result_key {
                let echoed = split::last(result, key).map_err(unread)?;
                if echoed.unwrap_or_default() != element.as_ref() {
                    return Err(response_mismatch());
                }
            }
            // The last of the outcome's two members is the one that is set.
            let mut chosen = None;
            for read in split::fields(result) {
                let field = read.map_err(|_| response_mismatch())?;
                if field.number == shape.result_item || field.number == shape.result_error {
                    chosen = Some(field);
                }
            }
            let chosen = chosen.ok_or_else(response_mismatch)?;
            let held = chosen.delimited().map_err(|_| response_mismatch())?;
            Ok(if chosen.number == shape.result_item {
                Ok(held)
            } else {
                Err(item_error(&held)?)
            })
        })
        .collect()
}

impl RawClient {
    /// Every element of the request's repeated field, sent in requests of at
    /// most 200 elements and 768 KiB, one after the other and as one caller.
    /// At most 4 batch requests of this client are in flight and at most 64
    /// wait; one past that fails its elements with `resource_exhausted`.
    /// Answers an encoded `bones.sdk.v1.BatchChunk`: one outcome per element,
    /// in request order. A failed request answers each of its elements.
    ///
    /// # Errors
    /// As [`RawClient::unary`] for the envelope and body, `invalid_argument`
    /// for a JSON codec, and `canceled` once the abort flag is raised.
    pub async fn batch(
        &self,
        envelope: &[u8],
        body: Bytes,
        shape: BatchShape,
        options: RawOptions,
    ) -> Result<Vec<u8>, Error> {
        use pb::batch_result::Outcome as Encoded;
        if options.codec != RawCodec::Proto {
            return Err(Error::invalid_argument("a raw batch is proto only"));
        }
        let refused = |_| Error::invalid_argument("the request is not a protobuf message");
        let elements = split::repeated(&body, shape.request_elements).map_err(refused)?;
        let template = split::without(&body, &[shape.request_elements]).map_err(refused)?;
        let ids = if shape.result_key.is_some() {
            elements
                .iter()
                .map(|id| String::from_utf8(id.to_vec()))
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
                .map_err(|_| Error::invalid_argument("an id is not a string"))?
        } else {
            None
        };
        let (call, idempotency, sending) = self.planned(envelope, body, options)?;
        let abort = call.abort.clone();
        let caller = CallCaller::batching(call, idempotency, Arc::default());
        let rpc = sending.procedure.trim_start_matches('/');
        let template_bytes = template.len();
        let template = RawTemplate {
            sending,
            template: template.into(),
            field: shape.request_elements,
            answers: Answers::Results(shape),
        };
        let tag_len = split::tag_len(shape.request_elements);
        // An abort drops the request in flight, which records it as cancelled.
        let answered = run::guarded(
            None,
            abort.as_ref(),
            Box::pin(async {
                Ok::<_, ConnectError>(if let Some(ids) = ids {
                    let explicit = Explicit {
                        rpc,
                        single: "",
                        batch: &batch_fn(),
                        template_bytes,
                    };
                    self.wire
                        .run_ids_as(&explicit, template, &ids, tag_len, &caller)
                        .await
                } else {
                    let explicit = Explicit {
                        rpc,
                        single: "",
                        batch: &batch_fn(),
                        template_bytes,
                    };
                    let sizes: Vec<usize> = elements
                        .iter()
                        .map(|element| delimited_bytes(tag_len, element.len()))
                        .collect();
                    self.wire
                        .run_items_as(&explicit, template, elements, &sizes, &caller)
                        .await
                })
            }),
        )
        .await
        .map_err(Error::from)?;
        Ok(pb::BatchChunk {
            results: answered
                .into_iter()
                .map(|outcome| pb::BatchResult {
                    outcome: Some(match outcome {
                        Ok(item) => Encoded::Item(item.into()),
                        Err(error) => Encoded::Error(Box::new(call_error(&Error::from(error)))),
                    }),
                    ..pb::BatchResult::default()
                })
                .collect(),
            ..pb::BatchChunk::default()
        }
        .encode_to_vec())
    }
}

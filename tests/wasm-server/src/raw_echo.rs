// SPDX-License-Identifier: MIT
//! `bones.test.v1.Raw/{Get,List,Batch,BatchList}`, served from the request bytes without a
//! schema, so a test reads exactly what a raw client sent.
//!
//! `Get` answers the request as it arrived.
//!
//! `List` reads field 1, a `PageRequest`, and walks three pages: the one with
//! no cursor, `p2`, `p3`. Each page holds one item, the request as it arrived. The cursor
//! `refused` is refused. A caller that holds a revision cache is given the
//! revision `r1`, and is answered "not modified" when it sends `"r1"` back,
//! whatever its other headers say.
//!
//! `Batch` reads field 1, the repeated ids, and answers one result per id:
//! the id in field 1, then field 2 an item or field 3 an `ItemError`. The
//! first item of a request is the request as it arrived, the others their id.
//! The id `ghost` is not found, `boom` fails its whole request, `short` loses
//! its result, and `peak` is answered with the most requests seen in flight.
//! An id starting with `slow` holds its request for 100 ms.
//!
//! `BatchList` reads field 1, the repeated parent ids, and answers one group per
//! id: the id in field 1, then field 2 its one item, the id, and field 3 a
//! `PageResponse` continuing at `p2`. The id `ghost` has field 4, an
//! `ItemError`, instead.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use connectrpc::dispatcher::UnaryResult;
use connectrpc::{ConnectError, EncodedBody, RequestContext, Response};

/// The procedures served here.
pub(crate) const SERVICE: &str = "bones.test.v1.Raw/";

#[derive(Default)]
pub(crate) struct Seen {
    in_flight: AtomicUsize,
    peak: AtomicUsize,
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// Every length-delimited body of field `number`.
fn delimited(message: &[u8], number: u64) -> Option<Vec<&[u8]>> {
    let mut held = Vec::new();
    let mut at = 0;
    while at < message.len() {
        let tag = varint(message, &mut at)?;
        let length = match tag & 7 {
            0 => {
                varint(message, &mut at)?;
                0
            }
            1 => 8,
            5 => 4,
            2 => usize::try_from(varint(message, &mut at)?).ok()?,
            _ => return None,
        };
        let body = message.get(at..at.checked_add(length)?)?;
        at += length;
        if tag >> 3 == number && tag & 7 == 2 {
            held.push(body);
        }
    }
    Some(held)
}

fn put(out: &mut Vec<u8>, number: u8, body: &[u8]) {
    out.push(number << 3 | 2);
    let mut length = body.len();
    while length >= 0x80 {
        out.push(length.to_le_bytes()[0] | 0x80);
        length >>= 7;
    }
    out.push(length.to_le_bytes()[0]);
    out.extend_from_slice(body);
}

fn malformed() -> ConnectError {
    ConnectError::invalid_argument("not a protobuf message")
}

const REVISION: &[u8] = b"r1";
/// [`REVISION`] as `if-none-match` states it: a quoted entity tag.
const HELD: &[u8] = b"\"r1\"";

fn list(request: &[u8], revision: Option<&[u8]>) -> Result<Vec<u8>, ConnectError> {
    let page = delimited(request, 1).ok_or_else(malformed)?.concat();
    let cursor = delimited(&page, 1).ok_or_else(malformed)?;
    let next: &[u8] = match cursor.last().copied().unwrap_or_default() {
        b"" => b"p2",
        b"p2" => b"p3",
        b"refused" => return Err(ConnectError::invalid_argument("refused cursor")),
        _ => b"",
    };
    let mut info = Vec::new();
    if !next.is_empty() {
        put(&mut info, 1, next);
    }
    if let Some(revision) = revision {
        put(&mut info, 2, revision);
    }
    let mut out = Vec::new();
    put(&mut out, 1, request);
    put(&mut out, 2, &info);
    Ok(out)
}

async fn batch(request: &[u8], seen: &Seen) -> Result<Vec<u8>, ConnectError> {
    let ids = delimited(request, 1).ok_or_else(malformed)?;
    if ids.contains(&&b"boom"[..]) {
        return Err(ConnectError::internal("boom"));
    }
    if ids.iter().any(|id| id.starts_with(b"slow")) {
        let now = seen.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        seen.peak.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
    let mut out = Vec::new();
    let mut echo = Some(request);
    for id in ids {
        if id == b"short" {
            continue;
        }
        let mut result = Vec::new();
        put(&mut result, 1, id);
        if id == b"ghost" {
            let mut error = Vec::new();
            put(&mut error, 1, b"not_found");
            put(&mut error, 2, b"no such widget");
            put(&mut result, 3, &error);
        } else if id == b"peak" {
            put(
                &mut result,
                2,
                seen.peak.load(Ordering::SeqCst).to_string().as_bytes(),
            );
        } else {
            put(&mut result, 2, echo.take().unwrap_or(id));
        }
        put(&mut out, 1, &result);
    }
    Ok(out)
}

fn batch_list(request: &[u8]) -> Result<Vec<u8>, ConnectError> {
    let mut out = Vec::new();
    for id in delimited(request, 1).ok_or_else(malformed)? {
        let mut group = Vec::new();
        put(&mut group, 1, id);
        if id == b"ghost" {
            let mut error = Vec::new();
            put(&mut error, 1, b"not_found");
            put(&mut error, 2, b"no such parent");
            put(&mut group, 4, &error);
        } else {
            let mut info = Vec::new();
            put(&mut info, 1, b"p2");
            put(&mut group, 2, id);
            put(&mut group, 3, &info);
        }
        put(&mut out, 1, &group);
    }
    Ok(out)
}

/// The call of `method`, the part of the path after [`SERVICE`].
pub(crate) fn call(
    method: &str,
    ctx: &RequestContext,
    request: Bytes,
    seen: Arc<Seen>,
) -> UnaryResult {
    let method = method.to_owned();
    let holds_cache = ctx.header("bones-list-cache").is_some();
    let confirms = ctx
        .header("if-none-match")
        .is_some_and(|sent| sent.as_bytes() == HELD);
    Box::pin(async move {
        let answer = match method.as_str() {
            "Get" => request.to_vec(),
            "List" => list(&request, holds_cache.then_some(REVISION))?,
            "Batch" => batch(&request, &seen).await?,
            "BatchList" => batch_list(&request)?,
            _ => return Err(ConnectError::unimplemented("no such method")),
        };
        let response = Response::new(EncodedBody::from(Bytes::from(answer)));
        Ok(if method == "List" && confirms {
            response.with_header("bones-not-modified", "1")
        } else {
            response
        })
    })
}

// SPDX-License-Identifier: MIT
//! A raw list: the walk of [`Call::list`] over a caller's encoded request. The
//! caller names the fields that page; the items stay bytes.

use std::sync::Arc;

use api_bones_batch::{HeaderPair, header_hash};
use api_bones_page::{
    CanonicalPagedRequest, ListResponse, PageInfo, PageOptions, PagedRequest, PagedResponse, Total,
    TotalKind,
};
use api_bones_rt::BoxFuture;
use bytes::Bytes;
use connectrpc::ConnectError;
use http::header::{HeaderName, HeaderValue};

use super::{RawClient, RawCodec, RawOptions, Sending, split};
use crate::call::{Attempt, PageSend};
use crate::error::Error;
use crate::handle::ListCall;

/// The field numbers a raw list pages by, from the method's own messages. The
/// fields inside `bones.v1.PageRequest` and `PageResponse` are the platform's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListShape {
    /// The request's `bones.v1.PageRequest`.
    pub request_page: u32,
    /// The response's repeated item field, of a length-delimited type.
    /// Scalar item fields are unsupported: a packed field arrives as one item per page.
    pub response_items: u32,
    /// The response's `bones.v1.PageResponse`.
    pub response_page: u32,
}

const CURSOR: u32 = 1;
const PAGE_SIZE: u32 = 2;

#[derive(Clone)]
pub(super) struct ListBody {
    body: Bytes,
    field: u32,
    cursor: String,
    page_size: Option<u32>,
    /// What besides the body shapes the answer: the caller's headers and the
    /// field numbers it is read by. Part of the revision cache key.
    vary: Vec<u8>,
}

impl ListBody {
    pub(super) fn new(
        body: Bytes,
        shape: ListShape,
        headers: &[(HeaderName, HeaderValue)],
    ) -> Result<Self, split::Malformed> {
        let field = shape.request_page;
        let page = split::merged(&body, field)?.unwrap_or_default();
        let cursor = split::last(&page, CURSOR)?.unwrap_or_default();
        Ok(Self {
            cursor: String::from_utf8(cursor.into()).map_err(|_| split::Malformed)?,
            body,
            field,
            page_size: None,
            vary: vary(shape, headers),
        })
    }

    /// The request with its page field holding `cursor` and `page_size`; the
    /// body as it was when neither differs from what it says.
    fn paged(&self, cursor: &str, page_size: Option<u32>) -> Result<Bytes, split::Malformed> {
        let page = split::merged(&self.body, self.field)?.unwrap_or_default();
        let stated = split::last(&page, CURSOR)?.unwrap_or_default();
        if stated == cursor.as_bytes() && page_size.is_none() {
            return Ok(self.body.clone());
        }
        let replaced: &[u32] = match page_size {
            Some(_) => &[CURSOR, PAGE_SIZE],
            None => &[CURSOR],
        };
        let mut next = split::without(&page, replaced)?;
        if !cursor.is_empty() {
            split::put_delimited(&mut next, CURSOR, cursor.as_bytes());
        }
        if let Some(size) = page_size {
            split::put_number(&mut next, PAGE_SIZE, u64::from(size));
        }
        let mut out = split::without(&self.body, &[self.field])?;
        split::put_delimited(&mut out, self.field, &next);
        Ok(out.into())
    }
}

impl PagedRequest for ListBody {
    fn set_page(&mut self, cursor: &str, page_size: Option<u32>) {
        cursor.clone_into(&mut self.cursor);
        self.page_size = page_size.filter(|size| *size > 0);
    }

    fn page_cursor(&self) -> &str {
        &self.cursor
    }
}

impl CanonicalPagedRequest for ListBody {
    fn encode(&self) -> Vec<u8> {
        // The body was read as a message when it was accepted.
        let mut out: Vec<u8> = self
            .paged(&self.cursor, self.page_size)
            .map(Into::into)
            .unwrap_or_default();
        // Fixed width at the end, so no body can be read as part of it.
        out.extend_from_slice(&self.vary);
        out
    }
}

fn vary(shape: ListShape, headers: &[(HeaderName, HeaderValue)]) -> Vec<u8> {
    let pairs: Vec<HeaderPair> = headers
        .iter()
        .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
        .collect();
    let mut out = header_hash(&pairs).to_vec();
    for field in [
        shape.request_page,
        shape.response_items,
        shape.response_page,
    ] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out
}

pub(super) struct ListPage {
    pub(super) items: Vec<Bytes>,
    pub(super) info: PageInfo,
}

impl ListPage {
    pub(super) fn read(body: &Bytes, shape: ListShape) -> Result<Self, split::Malformed> {
        let page = split::merged(body, shape.response_page)?.unwrap_or_default();
        let text = |number| -> Result<String, split::Malformed> {
            let held = split::last(&page, number)?.unwrap_or_default();
            String::from_utf8(held.into()).map_err(|_| split::Malformed)
        };
        let total = match split::merged(&page, 3)? {
            Some(total) => {
                let kind = match split::number_of(&total, 2)? {
                    Some(1) => Some(TotalKind::Estimate),
                    Some(2) => Some(TotalKind::Exact),
                    _ => None,
                };
                let value = split::number_of(&total, 1)?.unwrap_or_default();
                kind.map(|kind| Total { value, kind })
            }
            None => None,
        };
        Ok(Self {
            items: split::repeated(body, shape.response_items)?,
            info: PageInfo {
                next_cursor: text(1)?,
                revision: text(2)?,
                total,
            },
        })
    }
}

impl PagedResponse for ListPage {
    type Item = Bytes;

    fn split(self) -> (Vec<Bytes>, PageInfo) {
        (self.items, self.info)
    }

    fn encoded_len(item: &Bytes) -> usize {
        item.len()
    }
}

pub(super) fn refused(_: split::Malformed) -> Error {
    Error::invalid_argument("the request is not a protobuf message")
}

/// The send of one page of the list `sending` names.
pub(super) fn pages(sending: Sending, shape: ListShape) -> PageSend<ListBody, ListPage> {
    Arc::new(move |(request, attempt): (ListBody, Attempt)| {
        let sending = sending.clone();
        Box::pin(page(sending, shape, request, attempt))
            as BoxFuture<'static, Result<ListResponse<ListPage>, ConnectError>>
    })
}

async fn page(
    mut sending: Sending,
    shape: ListShape,
    request: ListBody,
    attempt: Attempt,
) -> Result<ListResponse<ListPage>, ConnectError> {
    let malformed = |_| ConnectError::internal("the list response cannot be split");
    sending.body = request
        .paged(&request.cursor, request.page_size)
        .map_err(malformed)?;
    let answer = sending.unary(attempt).await?;
    let not_modified = api_bones_batch::not_modified(&answer.headers);
    Ok(ListResponse {
        body: ListPage::read(&answer.body, shape).map_err(malformed)?,
        not_modified,
    })
}

impl RawClient {
    /// The pages of a list; each item is the encoded item message. A timeout
    /// bounds nothing here: each page has a list's own budget.
    ///
    /// # Errors
    /// As [`RawClient::unary`] for the envelope and body, and
    /// `invalid_argument` for a JSON codec, which cannot be split.
    pub fn list(
        &self,
        envelope: &[u8],
        body: Bytes,
        shape: ListShape,
        options: RawOptions,
        paging: PageOptions,
    ) -> Result<ListCall<Bytes>, Error> {
        if options.codec != RawCodec::Proto {
            return Err(Error::invalid_argument("a raw list is proto only"));
        }
        let (call, idempotency, sending) = self.planned(envelope, body.clone(), options)?;
        let request = ListBody::new(body, shape, &sending.headers).map_err(refused)?;
        Ok(call.list(idempotency, request, pages(sending, shape), paging))
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! How a loopback server of the test contract reads a request and builds its
//! answers: headers, the `cN` cursors, revisions and the response messages.
//! The fixture server and the Rust step lane's own server both answer with it.

use api_bones_contract_rust::{GetWidgetResponse, ListWidgetPartsResponse, PageResponse, Widget};
use bytes::Bytes;
use connectrpc::{CodecFormat, ConnectError, Encodable, RequestContext};

use crate::scenario::REVISION;

/// The text of the request header `name`; empty when the request has none.
#[must_use]
pub fn header(ctx: &RequestContext, name: &str) -> String {
    ctx.header(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// The request header `name`, lossily decoded; `None` when the request has
/// none, so an absent header reads apart from an empty one.
#[must_use]
pub fn optional_header(ctx: &RequestContext, name: &str) -> Option<String> {
    ctx.header(name)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

/// The zero-based index of the page a cursor `cN` names; the first page for
/// an empty cursor.
#[must_use]
pub fn paged_index(cursor: &str) -> usize {
    cursor
        .strip_prefix('c')
        .and_then(|index| index.parse::<usize>().ok())
        .unwrap_or(0)
}

/// The cursor of the page after `index` in a list of `pages` pages; empty at
/// the end.
fn next_cursor(index: usize, pages: usize) -> String {
    if index + 1 < pages {
        format!("c{}", index + 1)
    } else {
        String::new()
    }
}

/// The metadata of page `index` in a list of `pages` pages.
fn page_info(index: usize, pages: usize) -> PageResponse {
    PageResponse {
        next_cursor: next_cursor(index, pages),
        revision: REVISION.into(),
        ..Default::default()
    }
}

/// Whether a first-page read offers the current revision, so the answer is
/// "not modified".
#[must_use]
pub fn unchanged(ctx: &RequestContext, cursor: &str) -> bool {
    cursor.is_empty()
        && header(ctx, "bones-list-cache") == "1"
        && header(ctx, "if-none-match") == format!("\"{REVISION}\"")
}

/// The widget `id` named `name`.
#[must_use]
pub fn widget(id: &str, name: &str) -> Widget {
    Widget {
        id: id.to_owned(),
        name: name.to_owned(),
        ..Default::default()
    }
}

/// The widget `id` named `name` of kind `kind`.
#[must_use]
pub fn widget_of_kind(id: &str, name: &str, kind: &str) -> Widget {
    Widget {
        kind: kind.to_owned(),
        ..widget(id, name)
    }
}

/// The answer of `GetWidget`.
#[must_use]
pub fn widget_response(id: &str, name: &str) -> GetWidgetResponse {
    widget_response_of_kind(id, name, "")
}

/// The answer of `GetWidget` for a widget of kind `kind`.
#[must_use]
pub fn widget_response_of_kind(id: &str, name: &str, kind: &str) -> GetWidgetResponse {
    GetWidgetResponse {
        widget: widget_of_kind(id, name, kind).into(),
        ..Default::default()
    }
}

/// Page `index` of a widget's parts.
#[must_use]
pub fn parts_response(pages: &[Vec<String>], index: usize) -> ListWidgetPartsResponse {
    ListWidgetPartsResponse {
        items: pages.get(index).cloned().unwrap_or_default(),
        page: page_info(index, pages.len()).into(),
        ..Default::default()
    }
}

/// What the numbers server answers a list with: the page as the response
/// message `R` of the RPC that was called, or bytes no decoder reads.
pub enum NumbersBody<R> {
    /// A response message.
    Page(R),
    /// Bytes no decoder reads.
    Undecodable,
}

impl<R: Encodable<R>> Encodable<R> for NumbersBody<R> {
    fn encode(&self, codec: CodecFormat) -> Result<Bytes, ConnectError> {
        match self {
            Self::Page(page) => Encodable::<R>::encode(page, codec),
            // A varint tag whose continuation never ends.
            Self::Undecodable => Ok(Bytes::from_static(&[0xff, 0xff, 0xff])),
        }
    }
}

/// The numbers of one page and the page metadata that goes with them.
pub struct Numbered {
    /// The numbers.
    pub items: Vec<u32>,
    /// The page metadata.
    pub page: PageResponse,
}

/// Page `index` of the numbers list.
#[must_use]
pub fn numbered(pages: &[Vec<u32>], index: usize) -> Numbered {
    Numbered {
        items: pages.get(index).cloned().unwrap_or_default(),
        page: page_info(index, pages.len()),
    }
}

/// The numbers body for a list RPC, the page built into the response message
/// by `page`; a `None` page is the bytes no decoder reads.
#[must_use]
pub fn numbers_body<R>(
    numbered: Option<Numbered>,
    page: impl FnOnce(Numbered) -> R,
) -> NumbersBody<R> {
    numbered.map_or(NumbersBody::Undecodable, |n| NumbersBody::Page(page(n)))
}

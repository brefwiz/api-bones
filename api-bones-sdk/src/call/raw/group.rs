// SPDX-License-Identifier: MIT
//! A raw grouped list: one batch request per chunk of parents, one group per
//! parent, each continuing through the single List RPC from the page the batch
//! answered, as the identity the batch was made as.

use std::sync::Arc;

use api_bones_batch::{Explicit, response_mismatch};
use api_bones_page::{Page, PageOptions, PagedRequest as _};
use bytes::Bytes;
use connectrpc::ConnectError;

use super::batch::{Answered, Answers, RawTemplate, batch_fn, item_error};
use super::lane::CallCaller;
use super::list::{ListBody, ListPage, pages, refused};
use super::{ListShape, RawClient, RawCodec, RawOptions, split};
use crate::call::identity::WalkGuard;
use crate::call::run;
use crate::error::Error;
use crate::handle::ListCall;

/// The field numbers a raw grouped list splits and continues by.
#[derive(Debug, Clone)]
pub struct GroupShape {
    /// The batch request's repeated parent ids.
    pub request_elements: u32,
    /// The response's repeated group, one per parent sent.
    pub response_groups: u32,
    /// The group's key, which echoes the parent id at its position.
    pub group_key: u32,
    /// The group's repeated item.
    pub group_items: u32,
    /// The group's `bones.v1.PageResponse`.
    pub group_page: u32,
    /// The group's `bones.v1.ItemError`.
    pub group_error: u32,
    /// The single List request's parent id.
    pub list_parent: u32,
    /// The single List method's fields.
    pub list: ListShape,
    /// Every other field of the batch request, as pairs of its number there
    /// and in the single List request; `0` there leaves it out.
    pub carried: Vec<(u32, u32)>,
}

/// One parent's outcome.
pub struct RawGroup {
    /// The parent this group answers.
    pub parent: String,
    /// The list continuing from the batch's page, or why there is none.
    pub outcome: Result<ListCall<Bytes>, Error>,
}

/// What every group of one answer continues from.
struct Continuation<'a> {
    single: &'a [u8],
    /// The single List request without its parent.
    request: Bytes,
    parent_field: u32,
    list: ListShape,
    /// Where a group holds its page.
    group: ListShape,
    options: RawOptions,
    paging: PageOptions,
    walk: Arc<WalkGuard>,
}

/// One group of an answered chunk: its bytes, or why there is none.
pub(super) fn groups<K: AsRef<[u8]>>(body: &Bytes, shape: &GroupShape, sent: &[K]) -> Answered {
    let unread = |_| response_mismatch();
    let results = split::repeated(body, shape.response_groups).map_err(unread)?;
    if results.len() != sent.len() {
        return Err(response_mismatch());
    }
    results
        .into_iter()
        .zip(sent)
        .map(|(group, parent)| {
            let echoed = split::last(&group, shape.group_key).map_err(unread)?;
            if echoed.unwrap_or_default() != parent.as_ref() {
                return Err(response_mismatch());
            }
            Ok(
                match split::merged(&group, shape.group_error).map_err(unread)? {
                    Some(error) => Err(item_error(&error)?),
                    None => Ok(group),
                },
            )
        })
        .collect()
}

impl RawClient {
    /// The first page of every parent in the request's repeated field, asked
    /// in requests under the platform's limits, and one group per parent in
    /// request order, duplicates included. `batch` names the grouped method and
    /// `single` the List each group continues through. A failed request
    /// answers each of its groups.
    ///
    /// # Errors
    /// `invalid_argument` for an envelope or body that cannot be read, a JSON
    /// codec or a request field the shape does not carry, and `canceled` once
    /// the abort flag is raised.
    pub async fn grouped(
        &self,
        batch: &[u8],
        single: &[u8],
        body: Bytes,
        shape: GroupShape,
        options: RawOptions,
        paging: PageOptions,
    ) -> Result<Vec<RawGroup>, Error> {
        if options.codec != RawCodec::Proto {
            return Err(Error::invalid_argument("a raw grouped list is proto only"));
        }
        let elements = split::repeated(&body, shape.request_elements).map_err(refused)?;
        let template = split::without(&body, &[shape.request_elements]).map_err(refused)?;
        let template = Bytes::from(template);
        let continued = split::carried(&template, &shape.carried)
            .map_err(refused)?
            .ok_or_else(|| Error::invalid_argument("a request field is not carried"))?;
        let continued = Bytes::from(continued);
        let parents = elements
            .iter()
            .map(|id| String::from_utf8(id.to_vec()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Error::invalid_argument("an id is not a string"))?;
        let (call, idempotency, sending) = self.planned(batch, body, options.clone())?;
        // The List each group continues through, named on every request.
        let list = self.planned(single, Bytes::new(), options.clone())?.2;
        let abort = call.abort.clone();
        let walk = Arc::new(WalkGuard::default());
        let caller = CallCaller::batching(call, idempotency, Arc::clone(&walk));
        let shape = Arc::new(shape);
        let explicit = Explicit {
            rpc: sending.procedure.trim_start_matches('/'),
            single: list.procedure.trim_start_matches('/'),
            batch: &batch_fn(),
            template_bytes: template.len(),
        };
        let tag_len = split::tag_len(shape.request_elements);
        let asked = RawTemplate {
            sending,
            template,
            field: shape.request_elements,
            answers: Answers::Groups(Arc::clone(&shape)),
        };
        // An abort drops the request in flight, which records it as cancelled.
        let answered = run::guarded(None, abort.as_ref(), async {
            Ok::<_, ConnectError>(
                self.wire
                    .run_ids_as(&explicit, asked, &parents, tag_len, &caller)
                    .await,
            )
        })
        .await
        .map_err(Error::from)?;
        let continuation = Continuation {
            single,
            request: continued,
            parent_field: shape.list_parent,
            list: shape.list,
            group: ListShape {
                request_page: shape.list.request_page,
                response_items: shape.group_items,
                response_page: shape.group_page,
            },
            options,
            paging,
            walk,
        };
        parents
            .into_iter()
            .zip(answered)
            .map(|(parent, answer)| -> Result<RawGroup, Error> {
                let outcome = match answer {
                    Ok(group) => self.continued(&continuation, &parent, &group)?,
                    Err(failure) => Err(Error::from(failure)),
                };
                Ok(RawGroup { parent, outcome })
            })
            .collect()
    }

    /// The list of `parent` continuing from `group`'s page. The inner error is
    /// this group's alone; the outer one fails the whole call.
    fn continued(
        &self,
        from: &Continuation<'_>,
        parent: &str,
        group: &Bytes,
    ) -> Result<Result<ListCall<Bytes>, Error>, Error> {
        let Ok(first) = ListPage::read(group, from.group) else {
            return Ok(Err(Error::from(api_bones_batch::response_mismatch())));
        };
        let mut request = from.request.to_vec();
        split::put_delimited(&mut request, from.parent_field, parent.as_bytes());
        let request = Bytes::from(request);
        let (call, idempotency, mut sending) =
            self.planned(from.single, request.clone(), from.options.clone())?;
        // The batch's answer is no cached chain to revalidate.
        sending
            .headers
            .retain(|(name, _)| !matches!(name.as_str(), "bones-list-cache" | "if-none-match"));
        let mut request = ListBody::new(request, from.list, &sending.headers).map_err(refused)?;
        request.set_page("", None);
        let next = first.info.next_cursor;
        let page = Page {
            from_cache: false,
            has_next: !next.is_empty(),
            items: first.items.into(),
            revision: first.info.revision,
            total: first.info.total,
        };
        Ok(Ok(call.list_from(
            idempotency,
            request,
            pages(sending, from.list),
            from.paging,
            Arc::new(from.walk.forked()),
            move |walked| walked.seed_first_page(&page, next),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chunk_whose_groups_do_not_match_what_was_sent_is_refused() {
        let shape = GroupShape {
            request_elements: 1,
            response_groups: 1,
            group_key: 1,
            group_items: 2,
            group_page: 3,
            group_error: 4,
            list_parent: 2,
            list: ListShape {
                request_page: 1,
                response_items: 1,
                response_page: 2,
            },
            carried: Vec::new(),
        };
        let mut group = Vec::new();
        split::put_delimited(&mut group, 1, b"a");
        let mut body = Vec::new();
        split::put_delimited(&mut body, 1, &group);
        let body = Bytes::from(body);
        let (a, b) = (Bytes::from_static(b"a"), Bytes::from_static(b"b"));
        assert!(groups(&body, &shape, &[&a]).is_ok());
        assert!(groups(&body, &shape, &[&b]).is_err());
        assert!(groups(&body, &shape, &[&a, &b]).is_err());
    }
}

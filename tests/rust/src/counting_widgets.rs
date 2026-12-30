// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The widget reads of a server that counts what a caller sent it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use connectrpc::{RequestContext, Response, Router, handler_fn};

use crate::{
    BatchGetWidgetsRequest, BatchGetWidgetsResponse, ListWidgetPartsRequest,
    ListWidgetPartsResponse, PageResponse,
};

const WIDGETS: &str = "contract.v1.WidgetsService";

/// `router` counting the widget reads of the caller as well, in `sends`, each
/// list of parts with the revision it asked to have confirmed, in
/// `revisions_asked`. The parts of widget `w2` fill two pages, those of any
/// other widget one.
#[must_use]
pub fn widget_routes(
    router: Router,
    sends: Arc<AtomicUsize>,
    revisions_asked: Arc<Mutex<Vec<String>>>,
) -> Router {
    let batches = Arc::clone(&sends);
    router
        .route(
            WIDGETS,
            "BatchGetWidgets",
            handler_fn::<
                _,
                _,
                BatchGetWidgetsRequest,
                BatchGetWidgetsResponse,
                BatchGetWidgetsResponse,
            >(move |_: RequestContext, _: BatchGetWidgetsRequest| {
                batches.fetch_add(1, Ordering::SeqCst);
                async { Response::ok(BatchGetWidgetsResponse::default()) }
            }),
        )
        .route(
            WIDGETS,
            "ListWidgetParts",
            handler_fn::<
                _,
                _,
                ListWidgetPartsRequest,
                ListWidgetPartsResponse,
                ListWidgetPartsResponse,
            >(
                move |ctx: RequestContext, request: ListWidgetPartsRequest| {
                    sends.fetch_add(1, Ordering::SeqCst);
                    let revision = ctx
                        .header("if-none-match")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    revisions_asked
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(revision);
                    let first = request
                        .page
                        .as_option()
                        .is_none_or(|page| page.cursor.is_empty());
                    let next = if first && request.widget_id == "w2" {
                        "c1"
                    } else {
                        ""
                    };
                    async move {
                        Response::ok(ListWidgetPartsResponse {
                            items: vec!["p1".to_owned()],
                            page: buffa::MessageField::some(PageResponse {
                                next_cursor: next.to_owned(),
                                revision: "r1".to_owned(),
                                ..Default::default()
                            }),
                            ..Default::default()
                        })
                    }
                },
            ),
        )
}

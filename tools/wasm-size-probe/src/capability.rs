// SPDX-License-Identifier: MIT
//! The per-method glue a generated SDK declares for the batch, page and
//! stream runtimes, written once against the probe's `Catalog` service. Each
//! block is compiled only into the variants that carry that capability.

#[cfg(any(feature = "page", feature = "batch"))]
mod batched {
    use api_bones_transport::HttpTransport;

    use crate::generated::bones::probe::v1::{
        BatchGetItemsRequest, CatalogClient, GetItemRequest, Item, ListItemsRequest,
        ListItemsResponse,
    };

    /// The descriptor set the batch runtime reads its relations from.
    const DESCRIPTOR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/probe.fds"));

    api_bones_batch::batch_client!(
        client: CatalogClient<HttpTransport>,
        service: "bones.probe.v1.Catalog",
        descriptor: DESCRIPTOR,
    );

    api_bones_batch::paged_request!(ListItemsRequest, page);
    api_bones_batch::paged_response!(
        ListItemsResponse,
        item: Item,
        size: api_bones_batch::__private::item_len::message,
        items: items,
        page: page
    );

    impl From<&GetItemRequest> for BatchGetItemsRequest {
        fn from(request: &GetItemRequest) -> Self {
            Self {
                org: request.org.clone(),
                ..Self::default()
            }
        }
    }

    #[cfg(feature = "page")]
    api_bones_batch::paged_method!(
        ext: CatalogPaged,
        client: CatalogClient<HttpTransport>,
        lists: [{
            method: "bones.probe.v1.Catalog/ListItems",
            name: list_items,
            with_options: list_items_with_options,
            idempotency: api_bones_batch::__private::Idempotency::NoSideEffects,
            request: ListItemsRequest,
            response: ListItemsResponse,
        }],
    );

    #[cfg(feature = "batch")]
    api_bones_batch::batch_method! {
        ext: CatalogBatch,
        client: CatalogClient<HttpTransport>,
        get: {
            method: "bones.probe.v1.Catalog/GetItem",
            name: get_item,
            with_options: get_item_with_options,
            request: GetItemRequest,
            id: id,
            item: Item,
        },
        batch: {
            method: "bones.probe.v1.Catalog/BatchGetItems",
            name: batch_get_items,
            with_options: batch_get_items_with_options,
            template: BatchGetItemsRequest,
            ids: ids,
            ids_field: 1,
            results: results,
            outcome: crate::generated::bones::probe::v1::item_result::Outcome,
        },
    }
}

#[cfg(any(feature = "page", feature = "batch"))]
pub(crate) use batched::*;

#[cfg(feature = "stream")]
api_bones_stream::stream_controlled!(
    crate::generated::bones::probe::v1::WatchEvent,
    bones_control
);

/// One unary read through the Layer 2 call helper's sharing entry: identical
/// reads in flight at once on one env send one request.
#[cfg(feature = "read-share")]
mod read_share {
    use api_bones::connect::Idempotency;
    use api_bones_sdk::call::CallEnv;
    use api_bones_transport::HttpTransport;
    use wasm_bindgen::prelude::*;

    use crate::generated::bones::probe::v1::{EchoRequest, Probe1Client};

    /// The descriptor set the call helper reads each method's idempotency from.
    const DESCRIPTOR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/probe.fds"));

    fn fail(error: impl core::fmt::Display) -> JsError {
        JsError::new(&error.to_string())
    }

    /// One `Echo` read, shared with any identical read in flight.
    ///
    /// # Errors
    /// The RPC's failure.
    #[wasm_bindgen]
    pub async fn read_share_call(base: String) -> Result<String, JsError> {
        let (config, env) = CallEnv::anonymous().at(&base).map_err(fail)?;
        let request = EchoRequest {
            id: base,
            ..EchoRequest::default()
        };
        let send = request.clone();
        env.call("bones.probe.v1.Probe1", "Echo")
            .unary_shared(
                Idempotency::NoSideEffects,
                DESCRIPTOR,
                &request,
                move |attempt| {
                    let config = config.clone();
                    let request = send.clone();
                    async move {
                        let client =
                            Probe1Client::new(attempt.transport(HttpTransport::fetch()), config);
                        let reply = client
                            .echo_with_options(request, attempt.options()?)
                            .await?;
                        Ok(reply.into_owned().value)
                    }
                },
            )
            .await
            .map_err(fail)
    }
}

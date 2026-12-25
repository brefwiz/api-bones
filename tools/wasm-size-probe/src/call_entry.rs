// SPDX-License-Identifier: MIT
//! The entry points over the Rust core's raw calls, as a browser binding links
//! them: a session from the host's object, the envelope and body untouched, and
//! the call's codec, protocol, timeout, abort and `fetch`. Every input comes
//! from the caller, so the linker can drop no branch of the core.

use std::time::Duration;

use api_bones_sdk::call::raw::{RawClient, RawCodec, RawOptions, RawProtocol};
use api_bones_sdk::call::{AbortFlag, CallEnv};
use api_bones_transport::HostFetch;
use wasm_bindgen::prelude::*;

fn fail(error: impl core::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

/// The inputs every raw entry takes beside its envelope and body.
#[wasm_bindgen]
pub struct Entry {
    host: JsValue,
    base: String,
    json: bool,
    grpc_web: bool,
    timeout_ms: Option<u32>,
    signal: Option<web_sys::AbortSignal>,
    fetch: Option<js_sys::Function>,
}

#[wasm_bindgen]
impl Entry {
    /// The host object of the session, the service origin, JSON bodies in
    /// place of proto ones, gRPC-web in place of Connect, the timeout in
    /// milliseconds (unlimited without one), the signal that aborts the call
    /// and the `fetch` it is sent with.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new(
        host: JsValue,
        base: String,
        json: bool,
        grpc_web: bool,
        timeout_ms: Option<u32>,
        signal: Option<web_sys::AbortSignal>,
        fetch: Option<js_sys::Function>,
    ) -> Entry {
        Entry {
            host,
            base,
            json,
            grpc_web,
            timeout_ms,
            signal,
            fetch,
        }
    }
}

impl Entry {
    fn open(self) -> Result<(RawClient, RawOptions), JsError> {
        let client = RawClient::new(&CallEnv::from_host(self.host), &self.base).map_err(fail)?;
        let options = RawOptions {
            codec: if self.json {
                RawCodec::Json
            } else {
                RawCodec::Proto
            },
            protocol: if self.grpc_web {
                RawProtocol::GrpcWeb
            } else {
                RawProtocol::Connect
            },
            timeout: self
                .timeout_ms
                .map(|millis| Duration::from_millis(millis.into())),
            abort: Some(AbortFlag::from_signal(self.signal.as_ref())),
            fetch: self.fetch.map(HostFetch::new),
        };
        Ok((client, options))
    }
}

/// One raw unary call: the response body, then its metadata.
///
/// # Errors
/// The call's failure.
#[cfg(feature = "call-unary")]
#[wasm_bindgen]
pub async fn call_unary(
    entry: Entry,
    envelope: Vec<u8>,
    body: Vec<u8>,
) -> Result<Vec<u8>, JsError> {
    let (client, options) = entry.open()?;
    let response = client
        .unary(&envelope, body.into(), options)
        .await
        .map_err(fail)?;
    let mut out = response.body.to_vec();
    out.extend(response.metadata());
    Ok(out)
}

/// One raw server stream read to its end: the head, every message, the
/// trailers and the span.
///
/// # Errors
/// The stream's failure.
#[cfg(feature = "call-stream")]
#[wasm_bindgen]
pub async fn call_stream(
    entry: Entry,
    envelope: Vec<u8>,
    body: Vec<u8>,
) -> Result<Vec<u8>, JsError> {
    let (client, options) = entry.open()?;
    let stream = client
        .stream(&envelope, body.into(), options)
        .await
        .map_err(fail)?;
    let mut out = stream.head();
    while let Some(message) = stream.next().await.map_err(fail)? {
        out.extend_from_slice(&message);
    }
    out.extend(stream.trailers());
    out.extend(stream.span().unwrap_or_default().into_bytes());
    stream.cancel();
    Ok(out)
}

/// Every page of one raw keyset list, counted.
///
/// # Errors
/// A shape the core refuses, or a page's failure.
#[cfg(feature = "call-list")]
#[wasm_bindgen]
pub async fn call_list(
    entry: Entry,
    envelope: Vec<u8>,
    body: Vec<u8>,
    request_page: u32,
    response_items: u32,
    response_page: u32,
) -> Result<u32, JsError> {
    use api_bones_sdk::call::raw::ListShape;

    let (client, options) = entry.open()?;
    let shape = ListShape {
        request_page,
        response_items,
        response_page,
    };
    let list = client
        .list(&envelope, body.into(), shape, options, Default::default())
        .map_err(fail)?;
    let mut pages = 0_u32;
    while list.next().await.map_err(fail)?.is_some() {
        pages += 1;
    }
    list.cancel();
    Ok(pages)
}

/// The field numbers of a batch method: request elements, response results,
/// result item, result error and, for elements that are ids, the result key.
#[cfg(any(feature = "call-batch", feature = "call-merged"))]
fn batch_shape(fields: &[u32]) -> Result<api_bones_sdk::call::raw::BatchShape, JsError> {
    let [elements, results, item, error, key @ ..] = fields else {
        return Err(JsError::new("a batch shape has at least four fields"));
    };
    Ok(api_bones_sdk::call::raw::BatchShape {
        request_elements: *elements,
        response_results: *results,
        result_key: key.first().copied(),
        result_item: *item,
        result_error: *error,
    })
}

/// Field numbers paired as the core takes them.
#[cfg(any(feature = "call-merged", feature = "call-grouped"))]
fn pairs(fields: &[u32]) -> Vec<(u32, u32)> {
    fields.chunks_exact(2).map(|p| (p[0], p[1])).collect()
}

/// One explicit raw batch.
///
/// # Errors
/// A shape the core refuses, or the batch's failure.
#[cfg(feature = "call-batch")]
#[wasm_bindgen]
pub async fn call_batch(
    entry: Entry,
    envelope: Vec<u8>,
    body: Vec<u8>,
    fields: Vec<u32>,
) -> Result<Vec<u8>, JsError> {
    let (client, options) = entry.open()?;
    client
        .batch(&envelope, body.into(), batch_shape(&fields)?, options)
        .await
        .map_err(fail)
}

/// One raw Get, merged with the others in flight into one batch.
///
/// # Errors
/// A shape the core refuses, or the Get's failure.
#[cfg(feature = "call-merged")]
#[wasm_bindgen]
pub async fn call_merged(
    entry: Entry,
    single: Vec<u8>,
    batch: Vec<u8>,
    body: Vec<u8>,
    request_id: u32,
    fields: Vec<u32>,
    carried: Vec<u32>,
) -> Result<Vec<u8>, JsError> {
    use api_bones_sdk::call::raw::MergeShape;

    let (client, options) = entry.open()?;
    let shape = MergeShape {
        request_id,
        batch: batch_shape(&fields)?,
        carried: pairs(&carried),
    };
    let answer = client
        .merged(&single, &batch, body.into(), shape, options)
        .await
        .map_err(fail)?;
    Ok(answer.to_vec())
}

/// One raw grouped list, every parent's list followed to its end: the pages,
/// counted.
///
/// `fields` are the group shape's request elements, response groups, group key,
/// group items, group page, group error, list parent, then the single List's
/// request page, response items and response page.
///
/// # Errors
/// A shape the core refuses, or the first failure.
#[cfg(feature = "call-grouped")]
#[wasm_bindgen]
pub async fn call_grouped(
    entry: Entry,
    batch: Vec<u8>,
    single: Vec<u8>,
    body: Vec<u8>,
    fields: Vec<u32>,
    carried: Vec<u32>,
) -> Result<u32, JsError> {
    use api_bones_sdk::call::raw::{GroupShape, ListShape};

    let (client, options) = entry.open()?;
    let [
        request_elements,
        response_groups,
        group_key,
        group_items,
        group_page,
        group_error,
        list_parent,
        request_page,
        response_items,
        response_page,
    ] = fields[..]
    else {
        return Err(JsError::new("a group shape has ten fields"));
    };
    let shape = GroupShape {
        request_elements,
        response_groups,
        group_key,
        group_items,
        group_page,
        group_error,
        list_parent,
        list: ListShape {
            request_page,
            response_items,
            response_page,
        },
        carried: pairs(&carried),
    };
    let groups = client
        .grouped(
            &batch,
            &single,
            body.into(),
            shape,
            options,
            Default::default(),
        )
        .await
        .map_err(fail)?;
    let mut pages = 0_u32;
    for group in groups {
        let list = group.outcome.map_err(fail)?;
        while list.next().await.map_err(fail)?.is_some() {
            pages += 1;
        }
    }
    Ok(pages)
}

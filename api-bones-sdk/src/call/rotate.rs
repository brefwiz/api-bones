// SPDX-License-Identifier: MIT
//! A server stream that replaces itself before the server cuts it: the
//! rotation driver of `api-bones-stream` over the call's own open, so every
//! leg reads the credential the source holds when it is opened.

use std::sync::{Arc, Mutex, PoisonError};

use api_bones::connect::Idempotency;
use api_bones_rt::{BoxFuture, BoxStream, MaybeSend};
use api_bones_stream::{
    OpenRequest, STREAM_CONTROL_HEADER, STREAM_CONTROL_HEADER_VALUE, StreamControlled,
    rotating_stream,
};
use connectrpc::ConnectError;
use futures_util::Stream as FutureStream;

use super::identity::{self, WalkGuard};
use super::{Attempt, CALL_BUDGET, Call};
use crate::Stream;
use crate::error::Error;

type Items<Item> = BoxStream<'static, Result<Item, Error>>;

impl Call {
    /// A server stream that rotates onto a new one when the server announces
    /// it will cut it, so the caller reads one stream with no gap.
    ///
    /// As [`Call::stream`], and each send also declares that the client reads
    /// stream controls. `open` is called once for each stream, the first and
    /// every replacement, with the credential held at that time; it builds its
    /// transport inside the call when the replacement must ride a new
    /// connection. No control reaches the caller. `dedupe_key` names the key an
    /// item is deduplicated on across a switch; an item with no key is never
    /// dropped. A replacement that cannot prove continuity is closed and the
    /// stream ends or fails as the first one does.
    ///
    /// # Errors
    /// As [`Call::stream`], for the first open.
    pub async fn rotating_stream<Item, K, S, F, Fut>(
        self,
        idempotency: Idempotency,
        open: F,
        dedupe_key: K,
    ) -> Result<Stream<Item>, Error>
    where
        Item: StreamControlled + Clone + MaybeSend + 'static,
        K: Fn(&Item) -> Option<String> + MaybeSend + 'static,
        S: FutureStream<Item = Result<Item, ConnectError>> + MaybeSend + 'static,
        F: FnMut(Attempt) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = Result<S, ConnectError>> + MaybeSend + 'static,
    {
        let walk = self.walk_span()?;
        // One logical stream is one identity: every leg is checked against
        // the one the first open captured.
        let guard = Arc::new(WalkGuard::default());
        let opening = self.opening(&walk, &guard, idempotency);
        let open = Arc::new(Mutex::new(open));
        let declared = move || {
            let open = Arc::clone(&open);
            move |attempt: Attempt| {
                let attempt =
                    attempt.with_header(STREAM_CONTROL_HEADER, STREAM_CONTROL_HEADER_VALUE);
                (open.lock().unwrap_or_else(PoisonError::into_inner))(attempt)
            }
        };
        // The first leg is opened now, so its refusal is the call's.
        match opening.clone().open(declared()).await {
            Ok((items, latest)) => {
                let mut first = Some(items);
                let legs = rotating_stream(
                    move |_: OpenRequest| -> BoxFuture<'static, Result<Items<Item>, Error>> {
                        if let Some(items) = first.take() {
                            return Box::pin(std::future::ready(Ok(items)));
                        }
                        let mut opening = opening.clone();
                        if !opening.whole && opening.deadline.is_some() {
                            opening.deadline = Some(api_bones_rt::Instant::now() + CALL_BUDGET);
                        }
                        let send = declared();
                        Box::pin(async move {
                            let (items, _) = opening.open(send).await.map_err(Error::from)?;
                            Ok(items)
                        })
                    },
                    dedupe_key,
                );
                let items = identity::checked(Box::pin(legs), self.env.clone(), guard);
                Ok(self.streamed(items, walk, latest))
            }
            Err(error) => {
                let error = Error::from(error);
                walk.fail(&error);
                Err(error)
            }
        }
    }
}

// SPDX-License-Identifier: MIT
//! The two directions of a request's body on an h2 stream: the pump that
//! writes the request body into the stream under its flow control, and the
//! response body that reads the stream and returns its capacity.

use std::error::Error;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::Bytes;
use connectrpc::client::ClientBody;
use h2::{Reason, RecvStream, SendStream};
use http_body::{Body, Frame};
use http_body_util::BodyExt as _;

use crate::conn::InFlight;
use crate::socket::Socket;
use crate::{WireErrorCode, WireFacts, WireRecorder, WireStage};

type BoxError = Box<dyn Error + Send + Sync>;

/// Writes `body` into `stream`: data frames within the stream's flow-control
/// capacity, then trailers or the end of the stream. A failure resets the
/// stream; the request's reply carries the verdict, so it is only logged here.
/// Answers whether the whole request, end of stream included, was handed to the
/// connection.
pub(crate) async fn pump(mut body: ClientBody, mut stream: SendStream<Bytes>) -> bool {
    if let Err(failure) = forward(&mut body, &mut stream).await {
        tracing::debug!(
            target: "api_bones_transport",
            event = "request_body_failed",
            error = %failure,
        );
        stream.send_reset(Reason::CANCEL);
        return false;
    }
    true
}

async fn forward(body: &mut ClientBody, stream: &mut SendStream<Bytes>) -> Result<(), BoxError> {
    while let Some(frame) = body.frame().await {
        match frame?.into_data() {
            Ok(data) => {
                let last = body.is_end_stream();
                send_data(stream, data, last).await?;
                if last {
                    return Ok(());
                }
            }
            Err(frame) => {
                if let Ok(trailers) = frame.into_trailers() {
                    stream.send_trailers(trailers)?;
                    return Ok(());
                }
            }
        }
    }
    stream.send_data(Bytes::new(), true)?;
    Ok(())
}

/// Sends `data` in the pieces the stream's capacity allows, ending the stream
/// with the last piece when `last`.
async fn send_data(
    stream: &mut SendStream<Bytes>,
    mut data: Bytes,
    last: bool,
) -> Result<(), BoxError> {
    if data.is_empty() {
        if last {
            stream.send_data(data, true)?;
        }
        return Ok(());
    }
    while !data.is_empty() {
        stream.reserve_capacity(data.len());
        let mut available = stream.capacity();
        if available == 0 {
            available = std::future::poll_fn(|cx| stream.poll_capacity(cx))
                .await
                .ok_or("the stream closed before the request body was sent")??;
        }
        if available == 0 {
            continue;
        }
        let piece = data.split_to(available.min(data.len()));
        stream.send_data(piece, last && data.is_empty())?;
    }
    Ok(())
}

/// The body of a response: the stream's data frames, then its trailers. Each
/// data frame returns its flow-control capacity as it is handed out, so a
/// consumer that reads slowly slows the peer down.
///
/// Holds the connection's in-flight count up until it is dropped.
pub struct ResponseBody {
    received: RecvStream,
    data_done: bool,
    finished: bool,
    socket: Socket,
    reused: bool,
    /// Filled if the body is dropped before its end.
    recorder: Option<WireRecorder>,
    _flight: InFlight,
}

/// A response body that failed: the h2 failure, and the socket facts at the
/// moment of it. It displays as the h2 failure does.
#[derive(Debug)]
#[non_exhaustive]
pub struct ResponseBodyError {
    error: h2::Error,
    facts: Box<WireFacts>,
}

impl ResponseBodyError {
    pub(crate) fn wire(&self) -> &WireFacts {
        &self.facts
    }
}

impl fmt::Display for ResponseBodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl Error for ResponseBodyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.error)
    }
}

impl ResponseBody {
    pub(crate) fn new(received: RecvStream, flight: InFlight, socket: Socket) -> Self {
        Self {
            received,
            data_done: false,
            finished: false,
            socket,
            reused: false,
            recorder: None,
            _flight: flight,
        }
    }

    /// Records that the response rides a connection that existed before its
    /// attempt.
    pub(crate) fn reused(&mut self) {
        self.reused = true;
    }

    pub(crate) fn record_in(&mut self, recorder: WireRecorder) {
        self.recorder = Some(recorder);
    }

    fn stage(&self) -> WireStage {
        let stage = WireStage::AfterResponseHead;
        if self.reused { stage.reused() } else { stage }
    }

    fn failed(&mut self, error: h2::Error) -> ResponseBodyError {
        let stage = self.stage();
        // The error carries the facts; dropping the body adds none.
        self.recorder = None;
        ResponseBodyError {
            facts: Box::new(self.socket.stream_failure(stage, Some(&error))),
            error,
        }
    }
}

// Nothing in the body is pinned: h2 polls its stream through `&mut`.
impl Unpin for ResponseBody {}

impl Drop for ResponseBody {
    fn drop(&mut self) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        if !self.finished && !self.received.is_end_stream() {
            recorder.record(self.socket.facts(self.stage(), WireErrorCode::Canceled));
        }
    }
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = ResponseBodyError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, ResponseBodyError>>> {
        if self.finished {
            return Poll::Ready(None);
        }
        if !self.data_done {
            match ready!(self.received.poll_data(cx)) {
                Some(Ok(data)) => {
                    return Poll::Ready(Some(
                        self.received
                            .flow_control()
                            .release_capacity(data.len())
                            .map(|()| Frame::data(data))
                            .map_err(|error| self.failed(error)),
                    ));
                }
                Some(Err(error)) => return Poll::Ready(Some(Err(self.failed(error)))),
                None => self.data_done = true,
            }
        }
        let trailers = ready!(self.received.poll_trailers(cx));
        self.finished = true;
        Poll::Ready(
            trailers
                .transpose()
                .map(|t| t.map(Frame::trailers).map_err(|error| self.failed(error))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire_facts;

    #[test]
    fn a_failed_body_displays_as_its_h2_failure_and_carries_the_facts() {
        for reason in [h2::Reason::INTERNAL_ERROR, h2::Reason::CANCEL] {
            let error = h2::Error::from(reason);
            let shown = error.to_string();
            let facts =
                Socket::default().stream_failure(WireStage::AfterResponseHead, Some(&error));
            let failed = ResponseBodyError {
                error,
                facts: Box::new(facts),
            };
            assert_eq!(failed.to_string(), shown);
            let source = failed.source().expect("source");
            assert!(source.is::<h2::Error>());
            assert_eq!(source.to_string(), shown);
            let carried = wire_facts(&failed).expect("facts");
            assert_eq!(carried.stage, WireStage::AfterResponseHead);
            assert_eq!(
                carried.error_code,
                WireErrorCode::from_h2_code(reason.into())
            );
        }
    }
}

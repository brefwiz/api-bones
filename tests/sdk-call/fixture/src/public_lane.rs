// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A loopback server that answers every request with the widget `w1` and
//! reports the head each one arrived with. It speaks HTTP/1.1 and, as the
//! SDK's plaintext loopback transport does, HTTP/2 with prior knowledge.

use std::convert::Infallible;
use std::fmt::Write as _;
use std::io;
use std::net::SocketAddr;

use bytes::Bytes;
use http::{Request, Response, header};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;

/// A `GetWidgetResponse` holding the widget `w1` named `Anvil`, in protobuf.
const WIDGET: &[u8] = b"\n\x0b\n\x02w1\x12\x05Anvil";

/// The method and path of `request`, then one line per header, in lower case.
fn head_of(request: &Request<Incoming>) -> String {
    let mut head = format!("{} {}\r\n", request.method(), request.uri().path());
    for (name, value) in request.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        // Writing to a `String` cannot fail.
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.to_lowercase()
}

/// Starts the lane, which hands `keep` the head of each request it answers.
///
/// # Errors
/// When no loopback port can be bound.
pub async fn serve(
    keep: impl Fn(String) + Clone + Send + Sync + 'static,
) -> io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let keep = keep.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let keep = keep.clone();
                    async move {
                        let head = head_of(&request);
                        // Answering with request bytes unread would reset the stream.
                        let _ = request.into_body().collect().await;
                        keep(head);
                        let mut response = Response::new(Full::new(Bytes::from_static(WIDGET)));
                        response.headers_mut().insert(
                            header::CONTENT_TYPE,
                            header::HeaderValue::from_static("application/proto"),
                        );
                        Ok::<_, Infallible>(response)
                    }
                });
                // A connection that ends badly ends its own requests only.
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Ok(address)
}

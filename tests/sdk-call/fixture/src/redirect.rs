// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A server that answers every request with a redirect to another origin.

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;

use bytes::Bytes;
use http::{Request, Response, StatusCode, header};
use http_body_util::Empty;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// A loopback server that answers nothing and counts who connects to it.
#[derive(Debug)]
pub struct Second {
    listener: std::net::TcpListener,
    origin: String,
    connections: usize,
}

impl Second {
    /// Binds the server on a loopback address.
    ///
    /// # Errors
    /// The address cannot be bound.
    pub fn bind() -> io::Result<Self> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        Ok(Self {
            listener,
            origin,
            connections: 0,
        })
    }

    /// The `307` that sends a request of `path_and_query` to this server.
    #[must_use]
    pub fn redirect(&self, path_and_query: &str) -> Response<Empty<Bytes>> {
        temporary_redirect(&self.origin, path_and_query)
    }

    /// The connections made to the server since it was bound.
    pub fn connections(&mut self) -> usize {
        self.connections += std::iter::from_fn(|| self.listener.accept().ok()).count();
        self.connections
    }
}

fn temporary_redirect(origin: &str, path: &str) -> Response<Empty<Bytes>> {
    let mut response = Response::new(Empty::new());
    *response.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    if let Ok(location) = format!("{origin}{path}").parse() {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// Serves, on a loopback address and over HTTP/1 or cleartext HTTP/2, a
/// `307` to the same path under `origin` for every request.
///
/// # Errors
/// The address cannot be bound.
pub async fn serve(origin: String) -> io::Result<(JoinHandle<()>, SocketAddr)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let origin = origin.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let response = temporary_redirect(&origin, request.uri().path());
                    async move { Ok::<_, Infallible>(response) }
                });
                // A connection that ends badly ends its own requests only.
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Ok((task, address))
}

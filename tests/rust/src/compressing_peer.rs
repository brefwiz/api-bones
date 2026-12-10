// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A server peer that compresses its shed refusals.

use connectrpc::ConnectRpcService;
use connectrpc::compression::CompressionRegistry;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::{Service as _, service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;

/// Serves `service` over h2c with every `429` body compressed with `encoding`,
/// as a server that compresses its shed refusals sends it.
pub async fn serve_compressing(
    listener: TcpListener,
    service: ConnectRpcService,
    encoding: String,
) {
    let service = TowerToHyperService::new(service);
    while let Ok((tcp, _)) = listener.accept().await {
        let service = service.clone();
        let encoding = encoding.clone();
        let compressing = service_fn(move |request: http::Request<Incoming>| {
            let answer = service.call(request);
            let encoding = encoding.clone();
            async move {
                let (mut parts, body) = answer.await?.into_parts();
                let mut payload = body.collect().await?.to_bytes();
                if parts.status == http::StatusCode::TOO_MANY_REQUESTS {
                    payload = CompressionRegistry::default()
                        .compress(&encoding, &payload)
                        .expect("the contract names a supported encoding");
                    parts.headers.remove(http::header::CONTENT_LENGTH);
                    parts.headers.insert(
                        http::header::CONTENT_ENCODING,
                        http::HeaderValue::from_str(&encoding).expect("an encoding name"),
                    );
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(http::Response::from_parts(
                    parts,
                    Full::new(payload),
                ))
            }
        });
        tokio::spawn(
            hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tcp), compressing),
        );
    }
}

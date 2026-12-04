// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The `SessionService` of a server that knows its callers by certificate. The
//! native lane accepts the handshake that asks for one and hands the secured
//! connection here to be served.

use std::sync::Arc;

use api_bones_contract_rust::{
    OpenSessionRequest, OpenSessionResponse, SessionService, SessionServiceExt, WhoAmIRequest,
    WhoAmIResponse,
};
use connectrpc::{
    ConnectRpcService, Encodable, RequestContext, Response, Router, ServiceRequest, ServiceResult,
};
use http::{HeaderMap, Request};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tokio::io::{AsyncRead, AsyncWrite};
use tower_service::Service as _;

/// Answers every session call with the name of the server.
struct Named(String);

impl SessionService for Named {
    fn open_session<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, OpenSessionRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<OpenSessionResponse> + Send + use<'a>>>
    {
        std::future::ready(Ok(Response::new(OpenSessionResponse {
            session: self.0.clone(),
            ..Default::default()
        })))
    }

    fn who_am_i<'a>(
        &'a self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, WhoAmIRequest>,
    ) -> impl Future<Output = ServiceResult<impl Encodable<WhoAmIResponse> + Send + use<'a>>> {
        std::future::ready(Ok(Response::new(WhoAmIResponse {
            session: self.0.clone(),
            ..Default::default()
        })))
    }
}

/// Serves the session service of the server `name` over `io` until the caller
/// leaves, telling `observe` the headers of every request.
pub async fn serve_named<IO>(io: IO, name: String, observe: impl Fn(&HeaderMap) + Send + 'static)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let router = SessionServiceExt::register(Arc::new(Named(name)), Router::new());
    let connect = ConnectRpcService::new(router);
    let observe = std::sync::Mutex::new(observe);
    let service = service_fn(move |request: Request<Incoming>| {
        if let Ok(observe) = observe.lock() {
            observe(request.headers());
        }
        let mut connect = connect.clone();
        async move {
            connect
                .call(request)
                .await
                .map(|response| response.map(BodyExt::boxed_unsync))
        }
    });
    // A connection that ends badly ends its own requests only.
    let _ = Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(io), service)
        .await;
}

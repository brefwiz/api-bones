// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The front of the fixture: the control plane every language drives, and the
//! per-scenario namespace in front of the Connect services.
//!
//! - `GET /health` answers 200 once the fixture serves.
//! - `POST /scenario {slug, program_sha256}` opens a scenario and answers
//!   `{token, base_url, alt_base_url}`. The two base URLs are two addresses of
//!   the same scenario: a different port, so a cache keyed on the address of a
//!   server sees two servers.
//! - `POST /op {token, op}` runs one op: `{ok: true}` or `{ok: false, text}`;
//!   a query op adds `value`.
//! - `POST /scenario/end {token}` closes the scenario: red on an unscripted
//!   request or a gate still held.
//! - `/<token>/<service>/<method>` is a Connect call into the scenario.
//! - `/<service>/<method>` and `/public/<service>/<method>`, for a service of
//!   the contract package, are Connect calls with no token in the path: the
//!   address a page served from this origin calls, which every browser lane
//!   scenario owns alone. They go to the scenario opened last.

use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use api_bones_contract_rust::{
    EventsServiceExt, NumbersServiceExt, SessionServiceExt, WidgetsServiceExt,
};
use bytes::Bytes;
use connectrpc::{ConnectRpcService, Router};
use http::{HeaderValue, Method, Request, Response, StatusCode, Uri, header};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tower_service::Service as _;

use crate::ops::Op;
use crate::scenario::{Registry, SCENARIO_HEADER, SERVED, Scenario};
use crate::services::{Events, Numbers, Session, Widgets};
use crate::unprocessed;

type Body = UnsyncBoxBody<Bytes, Infallible>;

/// The most a control request may carry.
const CONTROL_LIMIT: usize = 8 << 20;

#[derive(Deserialize)]
struct Begin {
    slug: String,
    program_sha256: String,
}

#[derive(Deserialize)]
struct Run {
    token: String,
    op: Value,
}

#[derive(Deserialize)]
struct End {
    token: String,
}

/// The fixture's front: the scenarios and the Connect services they share.
struct Front {
    registry: Arc<Registry>,
    connect: ConnectRpcService<Router>,
    port: u16,
    alt_ip: IpAddr,
    /// Hands each scenario's own listener to the task that serves it.
    fresh: UnboundedSender<(TcpListener, Arc<Scenario>)>,
}

/// The fixture, bound and not yet serving.
pub struct Bound {
    primary: TcpListener,
    alt: TcpListener,
}

impl Bound {
    /// Binds the fixture's address and the second address it shows a client
    /// that must see another server.
    ///
    /// # Errors
    /// The address of either listener cannot be bound.
    pub async fn bind(addr: &str, alt_addr: &str) -> io::Result<Self> {
        Ok(Self {
            primary: TcpListener::bind(addr).await?,
            alt: TcpListener::bind(alt_addr).await?,
        })
    }

    /// The address the fixture serves.
    ///
    /// # Errors
    /// The listener has no local address.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.primary.local_addr()
    }

    /// The second address the fixture serves.
    ///
    /// # Errors
    /// The listener has no local address.
    pub fn alt_addr(&self) -> io::Result<SocketAddr> {
        self.alt.local_addr()
    }

    /// Serves until the process ends.
    ///
    /// # Errors
    /// The server stops on an I/O error.
    pub async fn serve(self) -> io::Result<()> {
        let registry = Arc::new(Registry::default());
        let router =
            WidgetsServiceExt::register(Arc::new(Widgets(Arc::clone(&registry))), Router::new());
        let router = NumbersServiceExt::register(Arc::new(Numbers(Arc::clone(&registry))), router);
        let router = EventsServiceExt::register(Arc::new(Events(Arc::clone(&registry))), router);
        let router = SessionServiceExt::register(Arc::new(Session(Arc::clone(&registry))), router);
        let (fresh, mut opened) = unbounded_channel();
        let front = Arc::new(Front {
            registry,
            connect: ConnectRpcService::new(router),
            port: self.primary.local_addr()?.port(),
            alt_ip: self.alt.local_addr()?.ip(),
            fresh,
        });
        let counted = Arc::clone(&front);
        tokio::spawn(async move {
            while let Some((listener, scenario)) = opened.recv().await {
                tokio::spawn(accept(listener, Arc::clone(&counted), Some(scenario)));
            }
        });
        let alt = tokio::spawn(accept(self.alt, Arc::clone(&front), None));
        let primary = tokio::spawn(accept(self.primary, front, None));
        let (primary, alt) = tokio::join!(primary, alt);
        primary.map_err(io::Error::other)??;
        alt.map_err(io::Error::other)?
    }
}

async fn accept(
    listener: TcpListener,
    front: Arc<Front>,
    counted: Option<Arc<Scenario>>,
) -> io::Result<()> {
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) if is_transient(&error) => continue,
            Err(error) => return Err(error),
        };
        if let Some(scenario) = &counted {
            scenario.with(|s| s.alt_connections += 1);
        }
        let front = Arc::clone(&front);
        tokio::spawn(async move {
            if unprocessed::is_http2(&stream).await
                && let Some(scenario) = front.current_scenario()
                && scenario.take_unprocessed()
            {
                // The refusing connection ends when its client leaves it.
                let _ = unprocessed::refuse(stream, scenario).await;
                return;
            }
            // One line per connection: an HTTP/1 request its caller drops ends
            // only when the connection closes, an HTTP/2 one with its stream.
            let peer = stream.peer_addr().ok();
            let logged = AtomicBool::new(false);
            let service = service_fn(move |request: Request<Incoming>| {
                if !logged.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "sdk-call-fixture: connection from {peer:?} speaks {:?}",
                        request.version()
                    );
                }
                let front = Arc::clone(&front);
                async move { Ok::<_, Infallible>(front.handle(request).await) }
            });
            // A connection that ends badly ends its own requests only.
            let _ = Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

/// Errors of one connection's accept that leave the listener usable.
fn is_transient(error: &io::Error) -> bool {
    use io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset, Interrupted};
    matches!(
        error.kind(),
        ConnectionAborted | ConnectionRefused | ConnectionReset | Interrupted
    )
}

fn respond(status: StatusCode, body: &Value) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())).boxed_unsync());
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn red(text: impl Into<String>) -> Response<Body> {
    respond(StatusCode::OK, &json!({"ok": false, "text": text.into()}))
}

fn bad_request(text: impl Into<String>) -> Response<Body> {
    respond(
        StatusCode::BAD_REQUEST,
        &json!({"ok": false, "text": text.into()}),
    )
}

/// The Connect method of a call to a page origin: the contract service and
/// method a path names at `/` or under `/public/`, which carries no scenario
/// token.
fn page_route(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/public").unwrap_or(path);
    rest.strip_prefix('/')
        .filter(|rest| rest.starts_with("contract.v1."))
}

/// The host a request addressed, without its port.
fn host_of<B>(request: &Request<B>) -> String {
    let authority = request
        .uri()
        .authority()
        .map(ToString::to_string)
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|host| host.to_str().ok())
                .map(str::to_owned)
        });
    let authority = authority.unwrap_or_else(|| "127.0.0.1".to_owned());
    match authority.rsplit_once(':') {
        Some((host, port))
            if !authority.ends_with(']') && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            host.to_owned()
        }
        _ => authority,
    }
}

impl Front {
    async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        let path = request.uri().path().to_owned();
        match (request.method().clone(), path.as_str()) {
            (Method::GET, "/health") => respond(StatusCode::OK, &json!({"ok": true})),
            (Method::POST, "/scenario") => self.begin(request).await,
            (Method::POST, "/op") => self.run(request).await,
            (Method::POST, "/scenario/end") => self.end(request).await,
            _ if page_route(&path).is_some() => self.page_call(request, &path).await,
            _ => match path.strip_prefix('/').and_then(|p| p.split_once('/')) {
                Some((token, rest)) if self.registry.get(token).is_some() => {
                    self.connect(request, token, rest).await
                }
                _ => respond(
                    StatusCode::NOT_FOUND,
                    &json!({"ok": false, "text": format!("no scenario or route at {path}")}),
                ),
            },
        }
    }

    async fn body<T: for<'de> Deserialize<'de>>(request: Request<Incoming>) -> Result<T, String> {
        let bytes = Limited::new(request.into_body(), CONTROL_LIMIT)
            .collect()
            .await
            .map_err(|error| format!("the request body could not be read: {error}"))?
            .to_bytes();
        serde_json::from_slice(&bytes).map_err(|error| format!("the request is malformed: {error}"))
    }

    async fn begin(&self, request: Request<Incoming>) -> Response<Body> {
        let host = host_of(&request);
        let begin: Begin = match Self::body(request).await {
            Ok(begin) => begin,
            Err(text) => return bad_request(text),
        };
        if begin.slug.is_empty() || begin.program_sha256.is_empty() {
            return bad_request("a scenario names its slug and its program_sha256");
        }
        // A listener of the scenario's own, never closed, so no later one is
        // given its port while a client still holds a connection to it.
        let alt = match TcpListener::bind((self.alt_ip, 0)).await {
            Ok(alt) => alt,
            Err(error) => return red(format!("no other address: {error}")),
        };
        let alt_port = match alt.local_addr() {
            Ok(address) => address.port(),
            Err(error) => return red(format!("no other address: {error}")),
        };
        let (token, scenario) = self.registry.open(begin.slug, begin.program_sha256);
        drop(self.fresh.send((alt, scenario)));
        respond(
            StatusCode::OK,
            &json!({
                "token": token,
                "base_url": format!("http://{host}:{}/{token}", self.port),
                "alt_base_url": format!("http://{host}:{alt_port}/{token}"),
            }),
        )
    }

    async fn run(&self, request: Request<Incoming>) -> Response<Body> {
        let run: Run = match Self::body(request).await {
            Ok(run) => run,
            Err(text) => return bad_request(text),
        };
        let Some(scenario) = self.registry.get(&run.token) else {
            return red("no scenario is open under this token");
        };
        let op: Op = match serde_json::from_value(run.op) {
            Ok(op) => op,
            Err(error) => return red(format!("not an op of the fixture: {error}")),
        };
        match op.run(&scenario).await {
            Ok(None) => respond(StatusCode::OK, &json!({"ok": true})),
            Ok(Some(value)) => respond(StatusCode::OK, &json!({"ok": true, "value": value})),
            Err(text) => red(text),
        }
    }

    async fn end(&self, request: Request<Incoming>) -> Response<Body> {
        let end: End = match Self::body(request).await {
            Ok(end) => end,
            Err(text) => return bad_request(text),
        };
        let Some(scenario) = self.registry.close(&end.token) else {
            return red("no scenario is open under this token");
        };
        match scenario.end() {
            Ok(()) => respond(StatusCode::OK, &json!({"ok": true})),
            Err(text) => red(format!("scenario {}: {text}", scenario.slug)),
        }
    }

    /// The scenario opened last, if it is still open.
    fn current_scenario(&self) -> Option<Arc<Scenario>> {
        self.registry
            .current()
            .and_then(|token| self.registry.get(&token))
    }

    /// Hands a call to a page origin to the scenario opened last.
    async fn page_call(&self, request: Request<Incoming>, path: &str) -> Response<Body> {
        let (Some(rest), Some(token)) = (page_route(path), self.registry.current()) else {
            return respond(
                StatusCode::NOT_FOUND,
                &json!({"ok": false, "text": format!("no scenario is open for {path}")}),
            );
        };
        self.connect(request, &token, rest).await
    }

    /// Hands a Connect call to the services, from the namespace of its
    /// scenario.
    async fn connect(&self, request: Request<Incoming>, token: &str, rest: &str) -> Response<Body> {
        if rest.starts_with("contract.v1.") && !SERVED.contains(&rest) {
            if let Some(scenario) = self.registry.get(token) {
                scenario.fault(format!("unscripted request {rest}"));
            }
        }
        let (mut parts, body) = request.into_parts();
        let mut target = format!("/{rest}");
        if let Some(query) = parts.uri.query() {
            target.push('?');
            target.push_str(query);
        }
        let mut uri = parts.uri.clone().into_parts();
        let redirect = self
            .registry
            .get(token)
            .and_then(|s| s.with(|s| s.second.as_ref().map(|second| second.redirect(&target))));
        if let Some(redirect) = redirect {
            return redirect.map(BodyExt::boxed_unsync);
        }
        let Ok(path_and_query) = target.parse() else {
            return bad_request("the path of the call is not a path");
        };
        uri.path_and_query = Some(path_and_query);
        let Ok(uri) = Uri::from_parts(uri) else {
            return bad_request("the path of the call is not a path");
        };
        parts.uri = uri;
        let Ok(value) = HeaderValue::from_str(token) else {
            return bad_request("the namespace of the call is not a token");
        };
        parts.headers.insert(SCENARIO_HEADER, value);
        match self
            .connect
            .clone()
            .call(Request::from_parts(parts, body))
            .await
        {
            Ok(response) => response.map(BodyExt::boxed_unsync),
            Err(never) => match never {},
        }
    }
}

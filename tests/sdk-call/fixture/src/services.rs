// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The widgets, numbers and events Connect services of the test contract.
//! Each request is routed to the scenario its path namespace names, recorded
//! there, and answered from that scenario's script.

use std::sync::Arc;
use std::time::Duration;

use api_bones::connect::{ErrorInfo, with_error_info};
use api_bones_contract_rust::{
    BatchGetWidgetsRequest, BatchGetWidgetsResponse, EventsService, GetWidgetRequest,
    GetWidgetResponse, ListIdempotentRequest, ListIdempotentResponse, ListNoSideEffectsRequest,
    ListNoSideEffectsResponse, ListRequest, ListResponse, ListWidgetPartsRequest,
    ListWidgetPartsResponse, NumbersService, OpenSessionRequest, OpenSessionResponse,
    SessionService, Tick, WatchRequest, WatchResponse, WhoAmIRequest, WhoAmIResponse,
    WidgetsService,
};
use connectrpc::{
    ConnectError, Encodable, ErrorCode, RequestContext, Response, ServiceRequest, ServiceResult,
    ServiceStream,
};
use futures_util::stream;
use http::{HeaderMap, HeaderValue};

use crate::paging::{
    Numbered, NumbersBody, header, numbered, numbers_body, optional_header, paged_index,
    parts_response, unchanged, widget_of_kind, widget_response_of_kind,
};
use crate::scenario::{
    Arrival, CSRF_HEADER, InFlight, RELAYED_HEADER, ROTATED_CSRF, Refusal, Registry,
    SCENARIO_HEADER, SESSION_COOKIE, Scenario, Service, cookie_of,
};
use crate::support::{batch_response, unserved_widget_methods};

/// What a request that was let in carries on: its scenario and the count that
/// keeps the server busy until the request is answered.
struct Entered {
    scenario: Arc<Scenario>,
    guard: InFlight,
}

/// Which request, and the list it reads, a service admits.
struct Request<'a> {
    service: Service,
    method: &'a str,
    page_size: u32,
    /// The cursor of a list request; `None` for any other request.
    cursor: Option<&'a str>,
}

/// Routes a request to its scenario, records it, parks it at the gate that
/// holds it, then refuses it as the script says: a request the script holds
/// and refuses is held before it hears the refusal.
async fn enter(
    registry: &Registry,
    ctx: &RequestContext,
    request: Request<'_>,
) -> Result<Entered, ConnectError> {
    let token = header(ctx, SCENARIO_HEADER);
    let scenario = registry
        .get(&token)
        .ok_or_else(|| ConnectError::not_found("no scenario of this namespace is open"))?;
    let admitted = scenario.admit(&Arrival {
        service: request.service,
        method: request.method,
        authorization: header(ctx, "authorization"),
        traceparent: header(ctx, "traceparent"),
        baggage: optional_header(ctx, "baggage"),
        client_sdk: optional_header(ctx, "x-client-sdk"),
        timeout_ms: header(ctx, "connect-timeout-ms")
            .parse()
            .unwrap_or_default(),
        page_size: request.page_size,
        first_page: request.cursor.is_some_and(str::is_empty),
        revision_carried: header(ctx, "bones-list-cache") == "1"
            && !header(ctx, "if-none-match").is_empty(),
        cookie: header(ctx, "cookie"),
        csrf: header(ctx, CSRF_HEADER),
        relayed: header(ctx, RELAYED_HEADER),
        origin: header(ctx, "origin"),
    });
    if let Some(gate) = &admitted.hold {
        scenario.park(gate, request.method, request.cursor).await;
    }
    if request.method == "WidgetsService/GetWidget" {
        let delay = scenario.with(|s| s.widget_delay_ms);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }
    if let Some((kind, retry_after_s)) = admitted.refusal {
        return Err(refusal(kind, retry_after_s));
    }
    Ok(Entered {
        scenario,
        guard: admitted.guard,
    })
}

fn refusal(kind: Refusal, retry_after_s: u64) -> ConnectError {
    match kind {
        Refusal::Unauthenticated => ConnectError::unauthenticated("the caller is not signed in"),
        Refusal::Unavailable => ConnectError::unavailable("the server is down"),
        Refusal::Internal => ConnectError::internal("the server failed"),
        Refusal::Csrf => {
            let mut headers = HeaderMap::new();
            headers.insert(CSRF_HEADER, HeaderValue::from_static(ROTATED_CSRF));
            ConnectError::permission_denied("the CSRF token is stale").with_headers(headers)
        }
        Refusal::ResourceExhausted => {
            let mut headers = HeaderMap::new();
            headers.insert(http::header::RETRY_AFTER, HeaderValue::from(retry_after_s));
            ConnectError::resource_exhausted("the server is throttling").with_headers(headers)
        }
    }
}

/// Refuses the cursor of the page the script expires on `service`.
fn refuse_expired(
    scenario: &Scenario,
    service: Service,
    index: usize,
    emitter: &str,
) -> Result<(), ConnectError> {
    if scenario.with(|s| s.expire) != Some((service, index)) {
        return Ok(());
    }
    Err(with_error_info(
        ConnectError::new(ErrorCode::FailedPrecondition, "the cursor expired"),
        &ErrorInfo {
            code: "CURSOR_EXPIRED".into(),
            emitter: emitter.into(),
            ..Default::default()
        },
    ))
}

/// The `WidgetsService` of the fixture.
#[derive(Clone)]
pub struct Widgets(pub Arc<Registry>);

impl WidgetsService for Widgets {
    async fn get_widget<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, GetWidgetRequest>,
    ) -> ServiceResult<impl Encodable<GetWidgetResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Widgets,
                method: "WidgetsService/GetWidget",
                page_size: 0,
                cursor: None,
            },
        )
        .await?;
        if let Some(refusal) = entered
            .scenario
            .with(|s| s.refused_widgets.get(&asked.id).cloned())
        {
            return Err(with_error_info(
                ConnectError::new(refusal.connect, "the widget is refused"),
                &refusal.info,
            ));
        }
        let (name, kind) = entered
            .scenario
            .with(|s| {
                s.widgets.get(&asked.id).map(|n| {
                    (
                        n.clone(),
                        s.kinds.get(&asked.id).cloned().unwrap_or_default(),
                    )
                })
            })
            .ok_or_else(|| ConnectError::not_found("no such widget"))?;
        let response = widget_response_of_kind(&asked.id, &name, &kind);
        match entered.scenario.with(|s| s.answer_baggage.clone()) {
            Some(baggage) => Ok(Response::new(response).with_header("baggage", baggage)),
            None => Response::ok(response),
        }
    }

    async fn batch_get_widgets<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, BatchGetWidgetsRequest>,
    ) -> ServiceResult<impl Encodable<BatchGetWidgetsResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Widgets,
                method: "WidgetsService/BatchGetWidgets",
                page_size: 0,
                cursor: None,
            },
        )
        .await?;
        let response = entered.scenario.with(|s| {
            batch_response(&asked.ids, |id| {
                s.widgets.get(id).map(|name| {
                    widget_of_kind(id, name, s.kinds.get(id).map_or("", String::as_str))
                })
            })
        });
        Response::ok(response)
    }

    async fn list_widget_parts<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListWidgetPartsRequest>,
    ) -> ServiceResult<impl Encodable<ListWidgetPartsResponse> + Send + use<'a>> {
        let asked = request.to_owned_message();
        let page = asked.page.clone().into_option().unwrap_or_default();
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Widgets,
                method: "WidgetsService/ListWidgetParts",
                page_size: page.page_size,
                cursor: Some(page.cursor.as_str()),
            },
        )
        .await?;
        let scenario = &entered.scenario;
        if !scenario.with(|s| s.widgets.contains_key(&asked.widget_id)) {
            return Err(ConnectError::not_found("no such widget"));
        }
        if unchanged(&ctx, &page.cursor) {
            return Ok(Response::new(ListWidgetPartsResponse::default())
                .with_header("bones-not-modified", "1"));
        }
        let index = paged_index(&page.cursor);
        refuse_expired(scenario, Service::Widgets, index, "widgets")?;
        let pages = scenario.with(|s| s.parts.get(&asked.widget_id).cloned().unwrap_or_default());
        Response::ok(parts_response(&pages, index))
    }

    unserved_widget_methods!(
        "the fixture serves only GetWidget, BatchGetWidgets and ListWidgetParts",
        serving list_widget_parts
    );
}

/// The `NumbersService` of the fixture.
#[derive(Clone)]
pub struct Numbers(pub Arc<Registry>);

impl Numbers {
    /// The page the cursor `cN` names, page `N`; `None` when the server is set
    /// to garble its answers.
    async fn page(scenario: &Scenario, cursor: &str) -> Result<Option<Numbered>, ConnectError> {
        let index = paged_index(cursor);
        let delay = scenario.with(|s| s.page_delay_ms);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        refuse_expired(scenario, Service::Numbers, index, "numbers")?;
        let (garble, pages) = scenario.with(|s| (s.garble, s.pages.clone()));
        if garble {
            return Ok(None);
        }
        Ok(Some(numbered(&pages, index)))
    }

    async fn enter(
        &self,
        ctx: &RequestContext,
        method: &str,
        page_size: u32,
        cursor: &str,
    ) -> Result<Entered, ConnectError> {
        enter(
            &self.0,
            ctx,
            Request {
                service: Service::Numbers,
                method,
                page_size,
                cursor: Some(cursor),
            },
        )
        .await
    }
}

impl NumbersService for Numbers {
    async fn list_no_side_effects<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListNoSideEffectsRequest>,
    ) -> ServiceResult<impl Encodable<ListNoSideEffectsResponse> + Send + use<'a>> {
        let page = request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default();
        let entered = self
            .enter(
                &ctx,
                "NumbersService/ListNoSideEffects",
                page.page_size,
                &page.cursor,
            )
            .await?;
        if unchanged(&ctx, &page.cursor) {
            return Ok(
                Response::new(NumbersBody::Page(ListNoSideEffectsResponse::default()))
                    .with_header("bones-not-modified", "1"),
            );
        }
        Response::ok(numbers_body(
            Self::page(&entered.scenario, &page.cursor).await?,
            |n| ListNoSideEffectsResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            },
        ))
    }

    async fn list_idempotent<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListIdempotentRequest>,
    ) -> ServiceResult<impl Encodable<ListIdempotentResponse> + Send + use<'a>> {
        let page = request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default();
        let entered = self
            .enter(
                &ctx,
                "NumbersService/ListIdempotent",
                page.page_size,
                &page.cursor,
            )
            .await?;
        Response::ok(numbers_body(
            Self::page(&entered.scenario, &page.cursor).await?,
            |n| ListIdempotentResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            },
        ))
    }

    async fn list<'a>(
        &'a self,
        ctx: RequestContext,
        request: ServiceRequest<'_, ListRequest>,
    ) -> ServiceResult<impl Encodable<ListResponse> + Send + use<'a>> {
        let page = request
            .to_owned_message()
            .page
            .into_option()
            .unwrap_or_default();
        let entered = self
            .enter(&ctx, "NumbersService/List", page.page_size, &page.cursor)
            .await?;
        Response::ok(numbers_body(
            Self::page(&entered.scenario, &page.cursor).await?,
            |n| ListResponse {
                items: n.items,
                page: n.page.into(),
                ..Default::default()
            },
        ))
    }
}

/// The `EventsService` of the fixture.
#[derive(Clone)]
pub struct Events(pub Arc<Registry>);

impl EventsService for Events {
    async fn watch(
        &self,
        ctx: RequestContext,
        request: ServiceRequest<'_, WatchRequest>,
    ) -> ServiceResult<ServiceStream<impl Encodable<WatchResponse> + Send + use<>>> {
        let count = request.to_owned_message().count.unwrap_or_default();
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Events,
                method: "EventsService/Watch",
                page_size: 0,
                cursor: None,
            },
        )
        .await?;
        let (every, refuse_after_first) = entered
            .scenario
            .with(|s| (Duration::from_millis(s.tick_ms), s.refuse_after_tick));
        let scenario = entered.scenario.slug.clone();
        ticks(scenario, entered.guard, count, every, refuse_after_first)
    }
}

/// `count` ticks, one every `every`. With `refuse_after_first`, the second
/// tick is replaced by a refusal that ends the stream: nothing follows it. The
/// request counts as in flight until its stream is dropped.
fn ticks(
    scenario: String,
    guard: InFlight,
    count: u32,
    every: Duration,
    refuse_after_first: bool,
) -> ServiceResult<ServiceStream<impl Encodable<WatchResponse> + Send + use<>>> {
    Response::stream_ok(stream::unfold(
        (0_u32, guard, scenario),
        move |(next, guard, scenario)| async move {
            if next >= count {
                eprintln!("sdk-call-fixture: scenario {scenario}: watch of {count} ticks ended");
                return None;
            }
            tokio::time::sleep(every).await;
            guard.touch();
            if refuse_after_first && next == 1 {
                let refused: Result<WatchResponse, ConnectError> =
                    Err(ConnectError::unauthenticated("the caller is not signed in"));
                return Some((refused, (count, guard, scenario)));
            }
            let tick: Result<WatchResponse, ConnectError> = Ok(WatchResponse {
                tick: Tick {
                    sequence: next,
                    ..Default::default()
                }
                .into(),
                ..Default::default()
            });
            Some((tick, (next + 1, guard, scenario)))
        },
    ))
}

/// The `SessionService` of the fixture: the cookie session of a backend for a
/// frontend. `OpenSession` sets the session cookie and hands out the CSRF
/// header of the session; `WhoAmI` reads the cookie back.
#[derive(Clone)]
pub struct Session(pub Arc<Registry>);

/// The session a `Cookie` header names; empty when it names none.
fn session_of(cookies: &str) -> String {
    cookie_of(cookies, SESSION_COOKIE)
        .unwrap_or_default()
        .to_owned()
}

/// The CSRF header value the server hands out for `session`.
fn csrf_of(session: &str) -> String {
    format!("csrf-{session}")
}

impl SessionService for Session {
    async fn open_session<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, OpenSessionRequest>,
    ) -> ServiceResult<impl Encodable<OpenSessionResponse> + Send + use<'a>> {
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Session,
                method: "SessionService/OpenSession",
                page_size: 0,
                cursor: None,
            },
        )
        .await?;
        let session = entered.scenario.open_session();
        Ok(Response::new(OpenSessionResponse {
            session: session.clone(),
            ..Default::default()
        })
        .with_header(
            http::header::SET_COOKIE,
            format!("{SESSION_COOKIE}={session}; HttpOnly; SameSite=Lax; Path=/"),
        )
        .with_header(CSRF_HEADER, csrf_of(&session)))
    }

    async fn who_am_i<'a>(
        &'a self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, WhoAmIRequest>,
    ) -> ServiceResult<impl Encodable<WhoAmIResponse> + Send + use<'a>> {
        let entered = enter(
            &self.0,
            &ctx,
            Request {
                service: Service::Session,
                method: "SessionService/WhoAmI",
                page_size: 0,
                cursor: None,
            },
        )
        .await?;
        let session = session_of(&header(&ctx, "cookie"));
        if entered.scenario.session_revoked(&session) {
            return Err(ConnectError::unauthenticated("the session was revoked"));
        }
        let mut response = Response::new(WhoAmIResponse {
            session: session.clone(),
            ..Default::default()
        });
        if !session.is_empty() {
            response = response.with_header(CSRF_HEADER, csrf_of(&session));
        }
        Ok(response)
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn session_of_reads_the_session_cookie() {
        assert_eq!(session_of("x=1; bw_session=s3"), "s3");
    }

    #[test]
    fn session_of_is_empty_without_the_cookie() {
        assert_eq!(session_of(""), "");
        assert_eq!(session_of("x=1"), "");
    }

    #[test]
    fn csrf_of_derives_from_the_session() {
        assert_eq!(csrf_of("s3"), "csrf-s3");
        assert_eq!(csrf_of(""), "csrf-");
    }
}

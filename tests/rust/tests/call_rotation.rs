// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Stream rotation through the SDK call entry, against a real Connect server
//! and the generated client.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api_bones::connect::Idempotency;
use api_bones_batch::{Credential, CredentialAsk, Identity};
use api_bones_contract_rust::{
    RotateRequest, RotateResponse, RotationService, RotationServiceClient, RotationServiceExt,
    rotate_response::Body,
};
use api_bones_sdk::call::{Attempt, CallEnv};
use api_bones_sdk::{Stream, shared_transport};
use api_bones_stream::{STREAM_CONTROL_HEADER, STREAM_CONTROL_HEADER_VALUE, StreamControl};
use buffa::Message;
use connectrpc::client::ClientConfig;
use connectrpc::{
    ConnectError, ConnectRpcService, Encodable, RequestContext, Response, Router, Server,
    ServiceRequest, ServiceResult, ServiceStream,
};
use futures_util::future::BoxFuture;
use futures_util::{StreamExt as _, stream};

/// What one open carried: the stream control header and the credential.
type Seen = Arc<Mutex<Vec<(Option<String>, Option<String>)>>>;

fn event(id: &str) -> RotateResponse {
    RotateResponse {
        body: Some(Body::Id(id.to_owned())),
        ..RotateResponse::default()
    }
}

fn checkpoint(live_from: u64, delivered_through: u64) -> RotateResponse {
    let control = StreamControl::Checkpoint {
        domain: "orders".to_owned(),
        live_from,
        delivered_through,
        epoch: 7,
    };
    control_frame(&control)
}

/// The response a server sends for `control` alone.
fn control_frame(control: &StreamControl) -> RotateResponse {
    RotateResponse::decode_from_slice(&control.to_proto_frame())
        .expect("a control-only frame decodes")
}

/// The first stream announces its cut and goes on; the second overlaps it and
/// continues past it. Neither ends.
struct Cutting {
    seen: Seen,
}

impl RotationService for Cutting {
    fn rotate(
        &self,
        ctx: RequestContext,
        _request: ServiceRequest<'_, RotateRequest>,
    ) -> impl Future<
        Output = ServiceResult<ServiceStream<impl Encodable<RotateResponse> + Send + use<>>>,
    > + Send {
        let header = |name: &str| {
            ctx.header(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let leg = {
            let mut seen = self.seen.lock().expect("seen");
            seen.push((header(STREAM_CONTROL_HEADER), header("authorization")));
            seen.len()
        };
        let script = if leg == 1 {
            vec![
                event("e-1"),
                checkpoint(0, 1),
                control_frame(&StreamControl::Drain { cut_in_ms: 30_000 }),
                event("e-2"),
                checkpoint(0, 2),
            ]
        } else {
            vec![event("e-2"), checkpoint(2, 2), event("e-3")]
        };
        let items =
            stream::iter(script.into_iter().map(Ok::<_, ConnectError>)).chain(stream::pending());
        std::future::ready(Response::stream_ok(items))
    }
}

/// The base URL of a server running [`Cutting`].
async fn serve(seen: Seen) -> String {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", bound.local_addr().expect("an address"));
    let router = RotationServiceExt::register(Arc::new(Cutting { seen }), Router::new());
    tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(router))
            .await
            .expect("serve");
    });
    url
}

/// An env of one identity whose every credential read carries a new token.
fn rotating_credential() -> CallEnv {
    let reads = Arc::new(AtomicUsize::new(0));
    CallEnv::new(move |_: CredentialAsk| {
        let token = reads.fetch_add(1, Ordering::SeqCst);
        async move {
            Ok::<_, ConnectError>(Credential {
                identity: Identity {
                    subject: "caller".to_owned(),
                    org: "org".to_owned(),
                },
                headers: vec![(
                    "authorization".to_owned(),
                    format!("Bearer {token}").into_bytes(),
                )],
            })
        }
    })
}

type Events = futures_util::stream::BoxStream<'static, Result<RotateResponse, ConnectError>>;

/// The open of one stream with the generated client.
fn opening(
    config: ClientConfig,
) -> impl FnMut(Attempt) -> BoxFuture<'static, Result<Events, ConnectError>> {
    move |attempt: Attempt| {
        let config = config.clone();
        Box::pin(async move {
            let transport = shared_transport(config.base_uri())
                .map_err(|error| ConnectError::internal(format!("{error:?}")))?;
            let client = RotationServiceClient::new(attempt.transport(transport), config);
            let open = client
                .rotate_with_options(RotateRequest::default(), attempt.options()?)
                .await?;
            let events = stream::unfold(Some(open), |state| async move {
                let mut open = state?;
                match open.message::<RotateResponse>().await {
                    Ok(Some(message)) => Some((Ok(message.to_owned_message()), Some(open))),
                    Ok(None) => None,
                    Err(error) => Some((Err(error), None)),
                }
            });
            Ok(events.boxed())
        })
    }
}

fn id_of(event: &RotateResponse) -> Option<String> {
    event.body.as_ref().map(|Body::Id(id)| id.clone())
}

async fn next_id(stream: &Stream<RotateResponse>) -> String {
    let event = tokio::time::timeout(Duration::from_secs(20), stream.next())
        .await
        .expect("an event in time")
        .expect("the stream has not failed")
        .expect("the stream has not ended");
    assert!(
        !event.bones_control.is_set(),
        "a control reached the caller"
    );
    id_of(&event).expect("an event has an id")
}

#[tokio::test]
async fn a_drained_stream_rotates_onto_a_new_credential() {
    let seen = Seen::default();
    let url = serve(Arc::clone(&seen)).await;
    let (config, env) = rotating_credential().at(&url).expect("a loopback env");
    let stream = env
        .call("contract.v1.RotationService", "Rotate")
        .rotating_stream(Idempotency::NoSideEffects, opening(config), id_of)
        .await
        .expect("the stream opens");

    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(next_id(&stream).await);
    }

    // `e-3` is on the second stream only, held until the switch, and the
    // second stream's `e-2` is not repeated.
    assert_eq!(ids, ["e-1", "e-2", "e-3"]);
    let seen = seen.lock().expect("seen");
    assert_eq!(seen.len(), 2, "one open per stream");
    for (control, credential) in seen.iter() {
        assert_eq!(control.as_deref(), Some(STREAM_CONTROL_HEADER_VALUE));
        assert!(credential.is_some(), "each open carries the credential");
    }
    assert_ne!(seen[0].1, seen[1].1, "the replacement reads it afresh");
}

#[tokio::test]
async fn a_stream_that_does_not_rotate_opens_once_and_declares_nothing() {
    let seen = Seen::default();
    let url = serve(Arc::clone(&seen)).await;
    let (config, env) = CallEnv::anonymous().at(&url).expect("a loopback env");
    let stream = env
        .call("contract.v1.RotationService", "Rotate")
        .stream(Idempotency::NoSideEffects, opening(config))
        .await
        .expect("the stream opens");

    assert_eq!(next_id(&stream).await, "e-1");
    assert_eq!(*seen.lock().expect("seen"), [(None, None)]);
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A refusal the credential source marks for its caller, through the batched
//! widgets client: each widget and list is answered with it, the server is
//! asked nothing further, and the refused list of parts confirms no revision
//! afterwards.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use api_bones_batch::{
    Batched, Credential, CredentialAsk, CredentialSource, Identity, source_refusal,
};
use api_bones_page::{PageError, PageErrorKind};
use api_bones_transport::HttpTransport;
use connectrpc::client::ClientConfig;
use connectrpc::{ConnectError, ConnectRpcService, ErrorCode, Router, Server};
use futures_util::StreamExt;

use crate::counting_widgets::widget_routes;
use crate::{
    BatchGetWidgetsRequest, ListWidgetPartsRequest, WidgetGets, WidgetsServiceClient,
    WidgetsServiceLists,
};

const MESSAGE: &str = "finish signing in";

type Client = Batched<WidgetsServiceClient<HttpTransport>>;

/// What the server and the source of one test saw.
#[derive(Default)]
struct Seen {
    /// The widget reads the server received.
    sends: Arc<AtomicUsize>,
    /// The credential reads the source refused.
    refused: AtomicUsize,
    /// Set once the source may refuse.
    armed: AtomicBool,
    /// The `if-none-match` of each list of parts the server received.
    revisions_asked: Arc<Mutex<Vec<String>>>,
}

impl Seen {
    fn sends(&self) -> usize {
        self.sends.load(Ordering::SeqCst)
    }

    fn last_revision_asked(&self) -> String {
        let asked = self
            .revisions_asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        asked.last().expect("no list reached the server").clone()
    }
}

/// A source that, once armed and the server received `after` requests, refuses
/// every read with a marked refusal.
fn refusing(seen: &Arc<Seen>, after: usize) -> impl CredentialSource + use<> {
    let seen = Arc::clone(seen);
    move |_: CredentialAsk| {
        let seen = Arc::clone(&seen);
        async move {
            if seen.armed.load(Ordering::SeqCst) && seen.sends() >= after {
                seen.refused.fetch_add(1, Ordering::SeqCst);
                return Err(source_refusal(ConnectError::new(
                    ErrorCode::PermissionDenied,
                    MESSAGE,
                )));
            }
            Ok(Credential {
                identity: Identity {
                    subject: "ada".to_owned(),
                    org: "acme".to_owned(),
                },
                headers: vec![(
                    "authorization".to_owned(),
                    b"Bearer source-refusal".to_vec(),
                )],
            })
        }
    }
}

/// The base URL of a server counting the widget reads it receives, as
/// [`widget_routes`] serves them.
async fn serve(seen: &Arc<Seen>) -> String {
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = bound.local_addr().expect("addr");
    let router = widget_routes(
        Router::new(),
        Arc::clone(&seen.sends),
        Arc::clone(&seen.revisions_asked),
    );
    // The server ends with the test's runtime.
    tokio::spawn(async move {
        bound
            .serve_with_service(ConnectRpcService::new(router))
            .await
            .expect("the counting server stopped serving");
    });
    format!("http://{addr}")
}

fn parts_of(widget_id: &str) -> ListWidgetPartsRequest {
    ListWidgetPartsRequest {
        widget_id: widget_id.to_owned(),
        ..Default::default()
    }
}

/// The error of the RPC that ended a list.
fn rpc_error(failure: PageError) -> ConnectError {
    match failure.kind {
        PageErrorKind::Rpc(error) => error,
        other => panic!("the list failed on its cursor: {other}"),
    }
}

/// Every part of widget `w1` listed through `client`.
///
/// # Errors
/// The error the list ended with.
async fn list_parts(client: &Client) -> Result<Vec<String>, ConnectError> {
    let call = client.list_widget_parts(parts_of("w1"));
    let items: Vec<_> = api_bones_page::ListCall::items(call).collect().await;
    items
        .into_iter()
        .map(|item| item.map_err(rpc_error))
        .collect()
}

/// A batched client, its list of parts cached, whose source marks its refusal
/// once armed and the server received `after` requests.
async fn cached_client(after: usize) -> (Arc<Seen>, Client) {
    let seen = Arc::new(Seen::default());
    let base_url = serve(&seen).await;
    let config = ClientConfig::new(base_url.parse().expect("a loopback uri"));
    let client = WidgetsServiceClient::new(HttpTransport::h2c(), config);
    let client = Batched::new(client, refusing(&seen, after)).expect("a credential-neutral client");
    for _ in 0..2 {
        list_parts(&client).await.expect("the parts are listed");
    }
    assert_eq!(
        seen.last_revision_asked(),
        "\"r1\"",
        "the list was not cached"
    );
    seen.sends.store(0, Ordering::SeqCst);
    (seen, client)
}

fn assert_refusal(error: &ConnectError) {
    assert_eq!(error.code, ErrorCode::PermissionDenied, "{error:?}");
    assert_eq!(error.message.as_deref(), Some(MESSAGE));
}

/// The next list of parts is sent once and carries no `if-none-match`.
async fn assert_no_revision_asked(seen: &Seen, client: &Client) {
    seen.armed.store(false, Ordering::SeqCst);
    seen.sends.store(0, Ordering::SeqCst);
    list_parts(client)
        .await
        .expect("the parts are listed again");
    assert_eq!(seen.sends(), 1);
    assert_eq!(seen.last_revision_asked(), "");
}

#[tokio::test]
async fn a_marked_refusal_reaches_every_widget_of_a_batched_read() {
    let (seen, client) = cached_client(0).await;

    seen.armed.store(true, Ordering::SeqCst);
    let widgets = client
        .batch_get_widgets(BatchGetWidgetsRequest {
            ids: vec!["w1".to_owned(), "w2".to_owned()],
            ..Default::default()
        })
        .await
        .into_vec();

    assert_eq!(widgets.len(), 2);
    for widget in widgets {
        assert_refusal(&widget.expect_err("a widget was read"));
    }
    assert_eq!(seen.sends(), 0);
}

#[tokio::test]
async fn a_marked_refusal_to_send_a_batched_list_drops_the_list_cache() {
    let (seen, client) = cached_client(0).await;

    seen.armed.store(true, Ordering::SeqCst);
    let error = list_parts(&client)
        .await
        .expect_err("the list did not fail");

    assert_refusal(&error);
    assert_eq!(seen.sends(), 0);
    assert_no_revision_asked(&seen, &client).await;
}

#[tokio::test]
async fn a_marked_refusal_to_deliver_a_batched_list_drops_the_list_cache() {
    let (seen, client) = cached_client(1).await;

    seen.armed.store(true, Ordering::SeqCst);
    let error = list_parts(&client)
        .await
        .expect_err("the list did not fail");

    assert_refusal(&error);
    assert_eq!(seen.sends(), 1);
    assert_no_revision_asked(&seen, &client).await;
}

#[tokio::test]
async fn a_marked_refusal_to_a_batched_page_fetched_ahead_outlasts_the_refusing_source() {
    let (seen, client) = cached_client(2).await;

    seen.armed.store(true, Ordering::SeqCst);
    let call = client.list_widget_parts(parts_of("w2"));
    let mut pages = std::pin::pin!(api_bones_page::ListCall::pages(call.prefetch(1)));
    pages.next().await.expect("page 1").expect("a page");
    tokio::time::timeout(Duration::from_secs(10), async {
        while seen.refused.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the source never refused the page fetched ahead");
    seen.armed.store(false, Ordering::SeqCst);
    let second = pages.next().await.expect("page 2");

    assert_refusal(&rpc_error(second.expect_err("the list did not fail")));
    assert_eq!(seen.sends(), 2);
    assert_no_revision_asked(&seen, &client).await;
}

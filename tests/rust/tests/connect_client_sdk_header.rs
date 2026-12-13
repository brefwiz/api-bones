// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../features/connect_client_sdk_header.feature`.

use api_bones_connect::connect_http_client;
use brefwiz_cucumber_steps::TwoPass;
use bytes::Bytes;
use connectrpc::client::{ClientTransport as _, full_body};
use cucumber::{given, then, when};
use tokio::net::TcpListener;

/// The response header the server echoes the named SDK in.
const SEEN: &str = "x-seen-client-sdk";

/// This scenario's server, and the SDK its answer says the request named.
#[derive(Debug, Default, cucumber::World)]
struct HeaderWorld {
    url: Option<String>,
    named: Option<String>,
    refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(HeaderWorld, refusals);

#[given("a server that records the SDK each request names")]
async fn a_recording_server(world: &mut HeaderWorld) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let addr = listener.local_addr().expect("an address");
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("a connection");
        let mut connection = h2::server::handshake(socket).await.expect("h2");
        while let Some(accepted) = connection.accept().await {
            let (request, mut respond) = accepted.expect("a request");
            let mut answer = http::Response::new(());
            if let Some(named) = request.headers().get("x-client-sdk") {
                answer.headers_mut().insert(SEEN, named.clone());
            }
            respond.send_response(answer, true).expect("answered");
        }
    });
    world.url = Some(format!("http://{addr}"));
}

/// A request to the scenario's server, naming `sdk` when the caller states one.
fn request(url: &str, sdk: Option<&str>) -> http::Request<connectrpc::client::ClientBody> {
    let mut request = http::Request::post(format!("{url}/pkg.Service/Method"));
    if let Some(sdk) = sdk {
        request = request.header("x-client-sdk", sdk);
    }
    request.body(full_body(Bytes::new())).expect("a request")
}

/// The SDK the answer says the request named.
fn seen<B>(answer: &http::Response<B>) -> Option<String> {
    answer
        .headers()
        .get(SEEN)
        .map(|value| value.to_str().expect("ASCII").to_owned())
}

#[when("the caller sends a request through the shared client naming no SDK")]
async fn sends_naming_none(world: &mut HeaderWorld) {
    let url = world.url.as_ref().expect("a server");
    let uri: http::Uri = url.parse().expect("a URI");
    let client = connect_http_client(&uri).await.expect("a client");
    let answer = client.send(request(url, None)).await.expect("answered");
    world.named = seen(&answer);
}

#[when(expr = "the caller sends a request through the shared client naming the SDK {string}")]
async fn sends_naming(world: &mut HeaderWorld, sdk: String) {
    let url = world.url.as_ref().expect("a server");
    let uri: http::Uri = url.parse().expect("a URI");
    let client = connect_http_client(&uri).await.expect("a client");
    let answer = client
        .send(request(url, Some(&sdk)))
        .await
        .expect("answered");
    world.named = seen(&answer);
}

#[then("the server read the SDK of the shared client package")]
fn read_the_package(world: &mut HeaderWorld) {
    let manifest = include_str!("../../../api-bones-transport/Cargo.toml");
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("the package states its version");
    assert_eq!(
        world.named,
        Some(format!("rust/{version};core={version};runtime=native"))
    );
}

#[then(expr = "the server read the SDK {string}")]
fn read_as_written(world: &mut HeaderWorld, sdk: String) {
    assert_eq!(world.named, Some(sdk));
}

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/connect_client_sdk_header.feature"
    )
    .to_owned();
    TwoPass {
        skip_tags: vec!["wip".into()],
        isolated_tag: "isolated".into(),
        parallel: 1,
    }
    .run::<HeaderWorld>(features)
    .await;
}

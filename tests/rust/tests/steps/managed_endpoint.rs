// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_managed_endpoint.feature`.

use std::sync::Arc;

use api_bones_transport::ManagedEndpoint;
use connectrpc::rustls;
use cucumber::{given, then, when};

use crate::world::ManagedEndpointWorld;

fn tls() -> Arc<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    Arc::new(config)
}

#[given("a bearer source with no credential")]
fn given_no_credential(world: &mut ManagedEndpointWorld) {
    world.source = Some(Arc::new(|| None::<String>));
}

#[given(expr = "a bearer source holding the credential {string}")]
fn given_credential(world: &mut ManagedEndpointWorld, token: String) {
    world.source = Some(Arc::new(move || Some(token.clone())));
}

#[given(expr = "a managed endpoint at {string} with the bearer {string}")]
fn given_endpoint(world: &mut ManagedEndpointWorld, url: String, token: String) {
    world.endpoint = Some(ManagedEndpoint {
        url,
        tls: tls(),
        bearer: Arc::new(move || Some(token.clone())),
    });
}

#[when("the source is asked for its bearer")]
fn when_asked(world: &mut ManagedEndpointWorld) {
    let source = world.source.as_ref().expect("no source given");
    world.presented = Some(api_bones_transport::BearerSource::bearer(source.as_ref()));
}

#[when(expr = "the provider refuses the bearer {string}")]
async fn when_refused(world: &mut ManagedEndpointWorld, refused: String) {
    let source = world.source.as_ref().expect("no source given");
    world.renewed = Some(
        api_bones_transport::BearerSource::renew_after_refusal(source.as_ref(), &refused).await,
    );
}

#[when("the endpoint is printed for debugging")]
fn when_printed(world: &mut ManagedEndpointWorld) {
    let endpoint = world.endpoint.as_ref().expect("no endpoint given");
    world.printed = Some(format!("{endpoint:?}"));
}

#[then("no bearer is presented")]
fn then_none(world: &mut ManagedEndpointWorld) {
    assert_eq!(world.presented, Some(None));
}

#[then(expr = "the bearer {string} is presented")]
fn then_presented(world: &mut ManagedEndpointWorld, expected: String) {
    assert_eq!(world.presented, Some(Some(expected)));
}

#[then("the source holds no different credential")]
fn then_cannot_renew(world: &mut ManagedEndpointWorld) {
    assert_eq!(world.renewed, Some(false));
}

#[then(expr = "the output names the URL {string}")]
fn then_names_url(world: &mut ManagedEndpointWorld, url: String) {
    assert!(world.printed().contains(&url), "{}", world.printed());
}

#[then(expr = "the output does not contain {string}")]
fn then_absent(world: &mut ManagedEndpointWorld, secret: String) {
    assert!(!world.printed().contains(&secret), "{}", world.printed());
}

#[then(expr = "the endpoint still presents the bearer {string}")]
fn then_endpoint_bearer(world: &mut ManagedEndpointWorld, expected: String) {
    let endpoint = world.endpoint.as_ref().expect("no endpoint given");
    let presented = api_bones_transport::BearerSource::bearer(endpoint.bearer.as_ref());
    assert_eq!(presented, Some(expected));
}

#[then("the output shows no TLS configuration")]
fn then_no_tls(world: &mut ManagedEndpointWorld) {
    assert!(
        !world.printed().contains("ClientConfig"),
        "{}",
        world.printed()
    );
}

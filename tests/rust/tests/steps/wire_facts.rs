// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `../../../features/connect_wire_facts.feature`.
//!
//! Every call goes through `api-bones-sdk`'s call helper over the native
//! `HttpTransport`, and the facts are read from `api_bones_sdk::Error::wire`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use api_bones::connect::Idempotency;
use api_bones_sdk::call::{AbortFlag, Attempt, CallEnv};
use api_bones_sdk::{Error, Stream};
use api_bones_transport::{
    CertificateFault, HttpTransport, PresentedIdentity, TlsVersion, WireErrorCode, WireFacts,
    WireStage,
};
use api_bones_wasm_test_server::fault::{CALLER_SPIFFE_ID, Fault, FaultPeer, Pki};
use buffa_types::google::protobuf::{Empty, EmptyView};
use connectrpc::client::{ClientConfig, call_unary};
use connectrpc::rustls;
use connectrpc::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use connectrpc::{ConnectError, Spec, StreamType};
use cucumber::gherkin::Step;
use cucumber::{given, then, when};

use crate::world::WireFactsWorld;

/// A call that has not finished by now never will.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

/// Where the fault peer of this lane listens.
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

const PING: Spec = Spec::client("/probe.v1.Probe/Ping", StreamType::Unary);
const WATCH: Spec = Spec::client("/probe.v1.Probe/Watch", StreamType::ServerStream);

/// The keys of the log line, in its order.
const LINE_KEYS: [&str; 10] = [
    "remote",
    "stage",
    "tls_version",
    "alpn",
    "bytes_written",
    "bytes_read",
    "error_code",
    "spiffe_id",
    "leaf_sha256",
    "not_after",
];

const STAGES: [WireStage; 9] = [
    WireStage::Dns,
    WireStage::TcpConnect,
    WireStage::TlsHandshake,
    WireStage::BeforeRequestWrite,
    WireStage::AfterRequestWrite,
    WireStage::AfterResponseHead,
    WireStage::ReusedBeforeRequestWrite,
    WireStage::ReusedAfterRequestWrite,
    WireStage::ReusedAfterResponseHead,
];

/// A transport that trusts the peer's CA and presents the caller's certificate.
fn transport(pki: &Pki) -> HttpTransport {
    transport_trusting(pki, &pki.ca_der)
}

/// As [`transport`], trusting the CA `anchor` alone.
fn transport_trusting(pki: &Pki, anchor: &[u8]) -> HttpTransport {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(anchor.to_vec()))
        .expect("the peer's CA");
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.caller.key_der.clone()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(roots)
        .with_client_auth_cert(vec![CertificateDer::from(pki.caller.cert_der.clone())], key)
        .expect("the caller's certificate");
    HttpTransport::tls(Arc::new(config))
}

fn dial(world: &mut WireFactsWorld, pki: Pki, addr: SocketAddr) {
    world.base_url = format!("https://{addr}");
    world.addr = Some(addr);
    world.transport = Some(transport(&pki));
    world.pki = Some(pki);
}

async fn start(world: &mut WireFactsWorld, fault: Fault) {
    let pki = Pki::mint(LOOPBACK).expect("certificates");
    let peer = FaultPeer::start(&pki, LOOPBACK, fault)
        .await
        .expect("fault peer");
    let addr = peer.addr;
    world.peer = Some(peer);
    dial(world, pki, addr);
}

#[given("a TLS 1.3 peer that resets the connection once it has read the request")]
async fn given_resetting(world: &mut WireFactsWorld) {
    start(world, Fault::ResetConnection { answered: 0 }).await;
}

#[given("a TLS 1.3 peer that answers one call and resets the connection on the next")]
async fn given_resetting_second(world: &mut WireFactsWorld) {
    start(world, Fault::ResetConnection { answered: 1 }).await;
}

#[given("a TLS 1.2 peer that refuses the client certificate during the handshake")]
async fn given_refusing_tls12(world: &mut WireFactsWorld) {
    start(world, Fault::RefuseCertificateTls12).await;
}

#[given("a TLS 1.3 peer that refuses the client certificate after its own Finished")]
async fn given_refusing_tls13(world: &mut WireFactsWorld) {
    start(world, Fault::RefuseCertificateTls13).await;
}

#[given("a TLS 1.3 peer that sends one stream item and then resets the stream")]
async fn given_stream_reset(world: &mut WireFactsWorld) {
    start(world, Fault::ResetStreamAfterItem).await;
}

#[given("a TLS 1.3 peer that sends a response head and then resets the stream")]
async fn given_head_reset(world: &mut WireFactsWorld) {
    start(world, Fault::ResetStreamAfterHead).await;
}

#[given("a TLS 1.3 peer that denies every call")]
async fn given_denying(world: &mut WireFactsWorld) {
    start(world, Fault::Deny).await;
}

#[given("a TLS 1.3 peer behind a gateway that times out with HTTP 504")]
async fn gateway_timeout(world: &mut WireFactsWorld) {
    start(world, Fault::GatewayTimeout).await;
}

#[then("the failure's hop headers are exactly")]
fn hop_headers_are(world: &mut WireFactsWorld, step: &Step) {
    let table = step.table.as_ref().expect("a table of headers");
    let expected: BTreeMap<String, String> = table
        .rows
        .iter()
        .map(|row| (row[0].clone(), row[1].clone()))
        .collect();
    let Some(Err(failure)) = &world.outcome else {
        panic!("the call did not fail");
    };
    let facts = failure.wire().expect("the failure carries no facts");
    let stated: BTreeMap<String, String> = facts
        .hop_headers
        .iter()
        .map(|header| (header.name.clone(), header.value.clone()))
        .collect();
    assert_eq!(stated, expected, "{failure}");
    for secret in ["authorization", "cookie", "set-cookie"] {
        assert!(!stated.contains_key(secret), "{secret} is a hop header");
    }
}

#[given("a TLS 1.3 peer whose issuer the caller does not trust")]
async fn given_untrusted_issuer(world: &mut WireFactsWorld) {
    start(world, Fault::Deny).await;
    let pki = world.pki.as_ref().expect("no peer given");
    world.transport = Some(transport_trusting(pki, &pki.stranger_der));
}

#[given("a TLS 1.3 peer whose certificate names another address")]
async fn given_misnamed(world: &mut WireFactsWorld) {
    start(world, Fault::MisnamedCertificate).await;
}

#[given("a TLS 1.3 peer that reads the request and never answers")]
async fn given_hanging(world: &mut WireFactsWorld) {
    start(world, Fault::Hang).await;
}

#[given("a port nothing listens on")]
async fn given_closed_port(world: &mut WireFactsWorld) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    dial(world, Pki::mint(LOOPBACK).expect("certificates"), addr);
}

#[given("an in-fleet peer named over cleartext HTTP")]
fn given_in_fleet(world: &mut WireFactsWorld) {
    world.base_url = "http://billing.prod.svc:8080".to_owned();
    world.transport = Some(HttpTransport::h2c());
}

/// One attempt of the probe's unary call.
async fn send_ping(
    attempt: Attempt,
    transport: HttpTransport,
    config: ClientConfig,
) -> Result<(), ConnectError> {
    let options = attempt.options()?;
    let transport = attempt.transport(transport);
    call_unary::<_, Empty, EmptyView>(&transport, &config, PING, Empty::default(), options)
        .await
        .map(drop)
}

fn anonymous_env() -> CallEnv {
    CallEnv::anonymous()
}

/// One unary call, never replayed by the SDK.
async fn ping(base_url: String, transport: HttpTransport, abort: AbortFlag) -> Result<(), Error> {
    let (config, env): (ClientConfig, CallEnv) = CallEnv::anonymous().at(&base_url)?;
    env.call("probe.v1.Probe", "Ping")
        .with_abort(abort)
        .unary(Idempotency::NonIdempotent, move |attempt| {
            send_ping(attempt, transport.clone(), config.clone())
        })
        .await
}

fn target(world: &WireFactsWorld) -> (String, HttpTransport) {
    (
        world.base_url.clone(),
        world.transport.clone().expect("no peer given"),
    )
}

#[when("the caller calls the peer")]
async fn when_call(world: &mut WireFactsWorld) {
    let (base_url, transport) = target(world);
    let call = ping(base_url, transport, AbortFlag::new());
    world.outcome = Some(
        tokio::time::timeout(CALL_TIMEOUT, call)
            .await
            .expect("the call ends"),
    );
}

// The call ends inside the SDK's own whole-call budget.
#[when("the caller calls a peer it cannot authenticate")]
async fn when_call_unauthenticated(world: &mut WireFactsWorld) {
    let base_url = world.base_url.clone();
    let transport = world.transport.clone().expect("no peer given");
    let env = anonymous_env();
    let (config, env) = env.at(&base_url).expect("the SDK dials the peer");
    let call = env.call("probe.v1.Probe", "Ping");
    world.outcome = Some(
        call.unary(Idempotency::NonIdempotent, move |attempt| {
            send_ping(attempt, transport.clone(), config.clone())
        })
        .await,
    );
}

/// The certificate fault of a failed call's socket facts.
fn certificate_of(outcome: Option<&Result<(), Error>>) -> Option<&'static str> {
    let error = outcome?.as_ref().err()?;
    error.wire()?.certificate.map(CertificateFault::as_str)
}

#[then(expr = "the certificate is refused as {string}")]
fn then_certificate(world: &mut WireFactsWorld, expected: String) {
    let want = Some(expected.as_str());
    assert_eq!(
        certificate_of(world.outcome.as_ref()),
        want,
        "{:?}",
        world.outcome
    );
}

#[given("the caller's first call to the peer succeeded")]
async fn given_first_call(world: &mut WireFactsWorld) {
    when_call(world).await;
    let outcome = world.outcome.take().expect("no call made");
    outcome.expect("the first call succeeds");
}

#[when("the caller calls the peer and aborts once the peer has read the request")]
async fn when_call_and_abort(world: &mut WireFactsWorld) {
    let (base_url, transport) = target(world);
    let abort = AbortFlag::new();
    let peer = world.peer.as_mut().expect("no peer given");
    let aborting = async {
        assert!(peer.request_read().await, "the peer stopped");
        abort.abort();
    };
    let call = async { ping(base_url, transport, abort.clone()).await };
    let (outcome, ()) =
        tokio::time::timeout(CALL_TIMEOUT, futures_util::future::join(call, aborting))
            .await
            .expect("the call ends");
    world.outcome = Some(outcome);
}

#[given("the caller opens a server stream to the peer")]
async fn given_open_stream(world: &mut WireFactsWorld) {
    let (base_url, transport) = target(world);
    let (config, env) = CallEnv::anonymous().at(&base_url).expect("a public peer");
    let open =
        env.call("probe.v1.Probe", "Watch")
            .stream(Idempotency::NonIdempotent, move |attempt| {
                let options = attempt.options();
                let transport = attempt.transport(transport.clone());
                let config = config.clone();
                async move { empty_stream!(transport, config, WATCH, options) }
            });
    let stream: Stream<()> = tokio::time::timeout(CALL_TIMEOUT, open)
        .await
        .expect("the open ends")
        .expect("the stream opens");
    world.stream = Some(stream);
}

#[given("the caller reads one item")]
async fn given_read_item(world: &mut WireFactsWorld) {
    let stream = world.stream.as_ref().expect("no stream opened");
    let item = tokio::time::timeout(CALL_TIMEOUT, stream.next())
        .await
        .expect("the read ends")
        .expect("an item");
    assert_eq!(item, Some(()));
}

#[when("the caller reads past it")]
async fn when_read_past(world: &mut WireFactsWorld) {
    let stream = world.stream.as_ref().expect("no stream opened");
    let read = tokio::time::timeout(CALL_TIMEOUT, stream.next())
        .await
        .expect("the read ends");
    world.outcome = Some(read.map(|item| panic!("the stream did not fail: {item:?}")));
}

fn failure(world: &WireFactsWorld) -> &Error {
    match world.outcome.as_ref().expect("no call made") {
        Ok(()) => panic!("the call did not fail"),
        Err(error) => error,
    }
}

#[then(expr = "the call fails with the Connect code {string}")]
fn then_code(world: &mut WireFactsWorld, expected: String) {
    let error = failure(world);
    assert_eq!(error.connect_code.as_wire(), expected, "{error:?}");
}

#[then(expr = "the call's ErrorInfo details have codes {string}")]
fn then_info_codes(world: &mut WireFactsWorld, codes: String) {
    let infos = failure(world).error_infos();
    let actual: Vec<_> = infos.iter().map(|info| info.code.as_str()).collect();
    assert_eq!(actual.join(","), codes);
}

#[then(expr = "the call is refused as {string}")]
fn then_refused(world: &mut WireFactsWorld, expected: String) {
    assert_eq!(failure(world).code, expected);
}

#[then(expr = "the failure message is {string}")]
fn then_message(world: &mut WireFactsWorld, expected: String) {
    assert_eq!(failure(world).message, expected);
}

#[then("the failure carries no socket facts")]
fn then_no_facts(world: &mut WireFactsWorld) {
    assert_eq!(failure(world).wire(), None);
}

/// The `| name | value |` rows of a step.
fn rows(step: &Step) -> BTreeMap<&str, &str> {
    let table = step.table.as_ref().expect("the step has a table");
    let rows: BTreeMap<&str, &str> = table
        .rows
        .iter()
        .map(|row| (row[0].as_str(), row[1].as_str()))
        .collect();
    assert_eq!(rows.len(), table.rows.len(), "a fact is listed twice");
    rows
}

/// SHA-256 of `der`, as 64 lowercase hex characters.
fn sha256_hex(der: &[u8]) -> String {
    let suite = rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256
        .tls13()
        .expect("a TLS 1.3 suite");
    suite
        .common
        .hash_provider
        .hash(der)
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn caller_identity(pki: &Pki) -> PresentedIdentity {
    let expiry = u64::try_from(pki.caller_not_after).expect("after the epoch");
    PresentedIdentity {
        spiffe_id: Some(CALLER_SPIFFE_ID.to_owned()),
        leaf_sha256: sha256_hex(&pki.caller.cert_der),
        not_after: UNIX_EPOCH + Duration::from_secs(expiry),
    }
}

#[then("the socket facts are exactly")]
fn then_facts(world: &mut WireFactsWorld, step: &Step) {
    let expected = rows(step);
    assert!(
        expected
            .keys()
            .all(|key| LINE_KEYS[..7].contains(key) || *key == "presented"),
        "an unknown fact: {expected:?}"
    );
    let error = failure(world);
    // Destructured whole, so a fact added to the type fails this step to compile.
    let WireFacts {
        remote,
        stage,
        tls_version,
        alpn,
        bytes_written,
        bytes_read,
        error_code,
        presented,
        certificate,
        hop_headers: _,
    } = error
        .wire()
        .unwrap_or_else(|| panic!("the failure carries no socket facts: {error:?}"))
        .clone();
    match expected.get("remote") {
        Some(&"the peer") => assert_eq!(remote, world.addr),
        Some(other) => panic!("an unknown remote: {other}"),
        None => assert_eq!(remote, None),
    }
    assert!(
        expected["stage"].split(" or ").any(|s| s == stage.as_str()),
        "stage {} of {error:?}",
        stage.as_str()
    );
    assert_eq!(
        tls_version.map(TlsVersion::as_str),
        expected.get("tls_version").copied()
    );
    assert_eq!(alpn.as_deref(), expected.get("alpn").copied());
    for (name, bytes) in [("bytes_written", bytes_written), ("bytes_read", bytes_read)] {
        match expected.get(name) {
            Some(&"positive") => assert!(bytes.is_some_and(|n| n > 0), "{name}: {bytes:?}"),
            Some(other) => panic!("an unknown byte count: {other}"),
            None => assert_eq!(bytes, None, "{name}"),
        }
    }
    assert_eq!(error_code.as_str(), expected["error_code"], "{error:?}");
    match expected.get("presented") {
        Some(&"the caller identity") => {
            let pki = world.pki.as_ref().expect("no peer given");
            assert_eq!(presented, Some(caller_identity(pki)));
        }
        Some(other) => panic!("an unknown identity: {other}"),
        None => assert_eq!(presented, None),
    }
    assert_eq!(certificate, None, "{error:?}");
}

#[given("the socket facts")]
fn given_facts(world: &mut WireFactsWorld, step: &Step) {
    let row = rows(step);
    assert_eq!(row.len(), LINE_KEYS.len(), "every fact is stated");
    let number = |name: &str| row[name].parse::<u64>().expect("a byte count");
    let not_after: jiff::Timestamp = row["not_after"].parse().expect("an RFC 3339 time");
    world.given = Some(WireFacts {
        remote: Some(row["remote"].parse().expect("an address")),
        stage: STAGES
            .into_iter()
            .find(|stage| stage.as_str() == row["stage"])
            .expect("a stage"),
        tls_version: Some(row["tls_version"].parse::<TlsVersion>().expect("a version")),
        alpn: Some(row["alpn"].to_owned()),
        bytes_written: Some(number("bytes_written")),
        bytes_read: Some(number("bytes_read")),
        error_code: row["error_code"]
            .parse::<WireErrorCode>()
            .expect("an error code"),
        presented: Some(PresentedIdentity {
            spiffe_id: Some(row["spiffe_id"].to_owned()),
            leaf_sha256: row["leaf_sha256"].to_owned(),
            not_after: SystemTime::from(not_after),
        }),
        certificate: None,
        hop_headers: Vec::new(),
    });
}

#[when("the facts are rendered as a log line")]
fn when_render(world: &mut WireFactsWorld) {
    let facts = world.given.as_ref().expect("no facts given");
    world.line = Some(facts.to_string());
}

#[then("their log line is")]
fn then_line(world: &mut WireFactsWorld, step: &Step) {
    let line = world.line.as_deref().expect("no line rendered");
    let expected = step.docstring.as_deref().expect("the line");
    assert_eq!(line, expected.trim());
}

#[then("the log line of the failure states its facts in the same order")]
fn then_failure_line(world: &mut WireFactsWorld) {
    let facts = failure(world).wire().expect("socket facts");
    let pki = world.pki.as_ref().expect("no peer given");
    let expected = format!(
        "remote={} stage=after_request_write tls_version=TLSv1.3 alpn=h2 \
         bytes_written={} bytes_read={} error_code=connection_reset \
         spiffe_id={CALLER_SPIFFE_ID} leaf_sha256={} not_after=2090-01-01T00:00:00Z",
        world.addr.expect("an address"),
        facts.bytes_written.expect("bytes written"),
        facts.bytes_read.expect("bytes read"),
        sha256_hex(&pki.caller.cert_der),
    );
    assert_eq!(facts.to_string(), expected);
}

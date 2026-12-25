// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Cucumber World for the shared contract lane.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use api_bones::connect::{ErrorInfo, ValidationFailureDetail};
use api_bones_connect::{ErrorArg, Idempotency, PreconditionedTransport, index_generated_policy};
use connectrpc::ConnectError;
use connectrpc::client::{BoxFuture, ClientBody, ClientTransport};
use cucumber::World;
use http::{Request, Response};
use http_body_util::Empty;

#[derive(Debug, Default, World)]
pub struct RetryWorld {
    pub failure: Option<ConnectError>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RetryWorld, refusals);

impl RetryWorld {
    /// The failure under test, or a panic naming the missing Given.
    pub fn failure(&self) -> &ConnectError {
        self.failure.as_ref().expect("no failure given")
    }
}

const PRECONDITION_METHOD: &str = "/pkg.v1.Svc/Method";

#[derive(Clone)]
struct RecordingTransport {
    seen: Arc<Mutex<Vec<http::HeaderMap>>>,
}

impl api_bones::connect::SendsThrough for RecordingTransport {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        visit(self);
    }
}

impl ClientTransport for RecordingTransport {
    type ResponseBody = Empty<bytes::Bytes>;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        self.seen.lock().unwrap().push(request.headers().clone());
        Box::pin(async { Ok(Response::new(Empty::new())) })
    }
}

#[derive(Debug, Default, World)]
pub struct PreconditionWorld {
    policy: Option<HashMap<String, Idempotency>>,
    caller_header: Option<String>,
    seen: Option<Arc<Mutex<Vec<http::HeaderMap>>>>,
    document: Option<String>,
    refusal: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PreconditionWorld, refusals);

impl PreconditionWorld {
    pub fn declare_policy_document(&mut self, version: u32, idempotency: &str) {
        let document = format!(
            r#"{{"schemaVersion": {version}, "methods": [{{
                "rpc": "{PRECONDITION_METHOD}",
                "procedure": "unary", "idempotency": "{idempotency}",
                "browserCache": {{"scope": "NO_STORE", "maxAgeSeconds": 0}},
                "sensitivity": "SENSITIVE", "maxEncodedUrlBytes": 4096
            }}]}}"#
        );
        self.policy = Some(index_generated_policy(&document).expect("supported schema version"));
    }

    /// A policy document whose `schemaVersion` is the given JSON literal, or
    /// absent.
    pub fn declare_raw_schema_version(&mut self, declared: &str) {
        let key = if declared == "absent" {
            String::new()
        } else {
            format!(r#""schemaVersion": {declared}, "#)
        };
        self.document = Some(format!(r#"{{{key}"methods": []}}"#));
    }

    pub fn build_client(&mut self) {
        let document = self.document.take().expect("no policy document given");
        self.refusal = index_generated_policy(&document)
            .err()
            .map(|e| e.to_string());
    }

    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    pub fn declare_method(&mut self, idempotency: Idempotency) {
        let mut policy = HashMap::new();
        policy.insert(PRECONDITION_METHOD.to_owned(), idempotency);
        self.policy = Some(policy);
    }

    pub fn declare_no_policy(&mut self) {
        self.policy = Some(HashMap::new());
    }

    pub fn set_caller_header(&mut self, value: &str) {
        self.caller_header = if value == "none" {
            None
        } else {
            Some(value.to_owned())
        };
    }

    pub async fn send(&mut self) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        self.seen = Some(seen.clone());
        let transport = PreconditionedTransport::new(
            RecordingTransport { seen },
            self.policy.take().expect("no method declared"),
        );
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("https://svc{PRECONDITION_METHOD}"));
        if let Some(value) = &self.caller_header {
            builder = builder.header("if-match", value.as_str());
        }
        let request = builder
            .body(connectrpc::client::full_body(bytes::Bytes::new()))
            .expect("build request");
        transport.send(request).await.expect("transport send");
    }

    pub fn sent_if_match(&self) -> Option<String> {
        let seen = self.seen.as_ref().expect("no call sent yet");
        let headers = seen.lock().unwrap();
        headers[0]
            .get("if-match")
            .map(|v| v.to_str().unwrap().to_owned())
    }
}

/// The failure under test, and what the SDK error type read from it.
#[derive(Debug, Default, World)]
pub struct ErrorInfoWorld {
    pub failure: Option<ConnectError>,
    pub read: Option<ReadError>,
    /// How building an `ErrorInfo` ended: `accepted`, or the bound that refused it.
    pub built: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ErrorInfoWorld, refusals);

/// What the error-localization contract renders, and how each step ended.
#[derive(Debug, Default, World)]
pub struct LocalizationWorld {
    pub subject: Option<LocalizationSubject>,
    /// The violations of the subject, once read.
    pub violations: Vec<api_bones_i18n::Violation>,
    pub localized: Option<api_bones_i18n::Localized>,
    /// The rule a refused `time_zone` option or argument construction named.
    pub refused: Option<String>,
    /// Whether building the arguments succeeded; `Err` carries the rule.
    pub built: Option<Result<(), String>>,
    pub registry: Option<serde_json::Value>,
    /// `(request, negotiated, expected)` per negotiated registry entry.
    pub negotiated: Vec<(String, String, String)>,
    /// What the empty request negotiated to.
    pub negotiated_empty: Option<String>,
    pub cldr_pin: Option<String>,
    /// The content-locale fixture case a scenario row names.
    pub content_case: Option<serde_json::Value>,
    /// What the case's function returned: the tag or content locale, or `None` for a refused tag.
    pub content_result: Option<Option<String>>,
    /// The platform locale one tag selected, or `None` for none.
    pub matched: Option<Option<&'static str>>,
    /// The pattern and arguments a formatting scenario names.
    pub message: Option<(String, api_bones_i18n::Args)>,
    /// What formatting the message returned, or why it was refused.
    pub formatted: Option<Result<String, String>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(LocalizationWorld, refusals);

/// What `localize` is given.
#[derive(Debug)]
pub enum LocalizationSubject {
    Connect(ConnectError),
    Problem(api_bones::ProblemJson),
    Failure(ValidationFailureDetail),
}

/// What an SDK error type built from the failure exposes.
#[derive(Debug)]
pub struct ReadError {
    pub code: Option<String>,
    pub emitter: Option<String>,
    pub text: String,
    pub args: BTreeMap<String, ErrorArg>,
    /// The `ErrorInfo` details the SDK read from the failure, in detail order.
    pub infos: Vec<ErrorInfo>,
    /// The violations the SDK read from the failure, in detail order.
    pub violations: Vec<ValidationFailureDetail>,
}

/// A refusal as the replay rule is given it.
#[derive(Debug, Default, World)]
pub struct CsrfReplayWorld {
    pub status: u16,
    pub refusal: Option<String>,
    pub sent: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(CsrfReplayWorld, refusals);

/// One request's identity header, what a server reads out of it, and the
/// version buckets that server has already admitted.
#[derive(Debug, Default, World)]
pub struct ClientSdkHeaderWorld {
    /// Language, version, core version and runtime of the SDK under test.
    pub sdk: Option<[String; 4]>,
    pub header: Option<String>,
    pub cap: api_bones::sdk_client::BucketCap,
    pub read: Option<api_bones::sdk_client::ClientIdentity>,
    pub formatted: Option<Result<String, api_bones::sdk_client::InvalidSdkVersion>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ClientSdkHeaderWorld, refusals);

/// A test certificate authority.
pub struct Authority {
    pub cert: rcgen::Certificate,
    pub key: rcgen::KeyPair,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authority").finish_non_exhaustive()
    }
}

/// A loopback HTTP/2 server behind TLS that asks for, but does not require, a
/// client certificate and answers every request with 200.
pub struct LoopbackServer {
    pub addr: std::net::SocketAddr,
    /// Set only from inside the request handler, so it stays `None` for a
    /// server that never served a request.
    saw_client_cert: std::sync::Arc<std::sync::Mutex<Option<bool>>>,
    task: tokio::task::JoinHandle<()>,
}

impl LoopbackServer {
    /// Serve `cert` with `key`, trusting `client_ca` for any client certificate.
    pub async fn start(
        cert: connectrpc::rustls::pki_types::CertificateDer<'static>,
        key: connectrpc::rustls::pki_types::PrivateKeyDer<'static>,
        client_ca: connectrpc::rustls::pki_types::CertificateDer<'static>,
    ) -> Self {
        use std::sync::{Arc, Mutex};

        let mut roots = connectrpc::rustls::RootCertStore::empty();
        roots.add(client_ca).expect("trusted ca");
        let client_auth =
            connectrpc::rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
                .allow_unauthenticated()
                .build()
                .expect("client verifier");
        let mut config = connectrpc::rustls::ServerConfig::builder()
            .with_client_cert_verifier(client_auth)
            .with_single_cert(vec![cert], key)
            .expect("server config");
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let saw_client_cert: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
        let recorded = saw_client_cert.clone();
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let has_cert = tls.get_ref().1.peer_certificates().is_some();
                    let service = hyper::service::service_fn(move |_req| {
                        *recorded.lock().expect("record") = Some(has_cert);
                        async {
                            Ok::<_, std::convert::Infallible>(http::Response::new(
                                http_body_util::Full::new(bytes::Bytes::from_static(b"ok")),
                            ))
                        }
                    });
                    let _ = hyper::server::conn::http2::Builder::new(
                        hyper_util::rt::TokioExecutor::new(),
                    )
                    .serve_connection(hyper_util::rt::TokioIo::new(tls), service)
                    .await;
                });
            }
        });
        Self {
            addr,
            saw_client_cert,
            task,
        }
    }

    /// Whether the last request arrived with a client certificate; `None` when
    /// the server never served one.
    pub fn saw_client_cert(&self) -> Option<bool> {
        *self.saw_client_cert.lock().expect("read")
    }
}

impl std::fmt::Debug for LoopbackServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopbackServer")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A pinned caller and the loopback server it connects to.
#[derive(Debug, Default, World)]
pub struct PinnedPeerWorld {
    /// The CA the bundle names, made on first use.
    pub test_ca: Option<Authority>,
    /// A CA the bundle does not name, made on first use.
    pub stranger_ca: Option<Authority>,
    /// The trust bundle the caller pins against, PEM.
    pub bundle: String,
    /// The certificate and key the server presents.
    pub server: Option<(
        connectrpc::rustls::pki_types::CertificateDer<'static>,
        connectrpc::rustls::pki_types::PrivateKeyDer<'static>,
    )>,
    /// The server a caller connects to.
    pub loopback: Option<LoopbackServer>,
    /// How the one request ended, once a caller has connected.
    pub outcome: Option<Result<u16, connectrpc::ConnectError>>,
    /// How building a caller ended, once one has been built.
    pub built: Option<Result<(), api_bones_connect::PinnedPeerError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PinnedPeerWorld, refusals);

/// The error enum an emitter declares, the catalog strings it ships and the
/// outcome of the `error-catalog` check over them.
#[derive(Debug, Default, cucumber::World)]
pub struct ErrorCatalogWorld {
    pub emitter: String,
    /// Each enum value with the `name:kind` arguments it declares, in order.
    pub values: Vec<(String, Vec<String>)>,
    pub strings: std::collections::BTreeMap<String, String>,
    pub outcome: Option<Result<(), Vec<api_bones_i18n::Issue>>>,
    /// The locales of the platform catalogs the check ran over.
    pub checked_locales: Vec<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ErrorCatalogWorld, refusals);

/// The record under test, as the descriptor set it compiles to.
#[derive(Default, cucumber::World)]
pub struct FieldLabelsWorld {
    pub source: String,
    pub pool: Option<prost_reflect::DescriptorPool>,
    /// Why the contract was refused at compile, when it was.
    pub refusal: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(FieldLabelsWorld, refusals);

impl std::fmt::Debug for FieldLabelsWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldLabelsWorld").finish_non_exhaustive()
    }
}

/// The keyed write contract under test and the outcome of each rule over it.
#[derive(Default, cucumber::World)]
pub struct KeyedWriteWorld {
    pub source: String,
    pub pool: Option<prost_reflect::DescriptorPool>,
    pub batch_outcome: Option<Result<(), api_bones_automation::BatchOfError>>,
    pub key_outcome: Option<Result<(), api_bones_automation::IdempotencyKeyError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(KeyedWriteWorld, refusals);

impl std::fmt::Debug for KeyedWriteWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyedWriteWorld").finish_non_exhaustive()
    }
}

/// The provider a scenario declares, and the contract it compiles to.
#[derive(Debug, Default, cucumber::World)]
pub struct DelegationTemplatesWorld {
    pub rpc_scopes: Vec<String>,
    pub public_scopes: Vec<String>,
    pub capabilities: Vec<String>,
    pub singular_capability: Option<String>,
    /// Each capability the provider consumes.
    pub required_capabilities: Vec<String>,
    /// The `CapabilityAudience` value name the service declares, if any.
    pub audience: Option<String>,
    pub broker_scopes: Vec<(String, String)>,
    /// Broker scopes of a separate, RPC-free events service: capability, scope
    /// and the capability implying it.
    pub events_scopes: Vec<(String, String, Option<String>)>,
    /// The templates the separate events service ships.
    pub events_templates: Vec<String>,
    /// Each group with the scopes its entry lists; empty for a group listing none.
    pub groups: Vec<(String, Vec<String>)>,
    pub dimensions: Vec<String>,
    pub templates: Vec<String>,
    /// Each capability flagged as an approval capability, with its label text.
    pub approvals: Vec<(String, String)>,
    /// Each invitation reference namespace the provider answers for.
    pub invitation_namespaces: Vec<String>,
    /// Each default role the provider asks for: name, label and groups.
    pub default_roles: Vec<(String, String, String)>,
    pub default_role_translations: Vec<(String, String, String)>,
    /// Default role name and the comma-separated roles it includes.
    pub default_role_includes: Vec<(String, String)>,
    /// Default role name and the comma-separated consumed groups it holds.
    pub default_role_consumed_groups: Vec<(String, String)>,
    pub second_rpc_scopes: Vec<String>,
    pub second_templates: Vec<String>,
    /// The contract leaves out the import that declares the templates option.
    pub without_templates_import: bool,
    pub pool: Option<prost_reflect::DescriptorPool>,
    pub outcome:
        Option<Result<(), api_bones_protos::delegation_templates::DelegationTemplateError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(DelegationTemplatesWorld, refusals);

/// The stream control under test: the control a scenario declares, the frame
/// it was written into, and what the codec read back from that frame.
#[derive(Default, cucumber::World)]
pub struct StreamControlWorld {
    pub source: String,
    pub pool: Option<prost_reflect::DescriptorPool>,
    pub control: Option<api_bones_stream::StreamControl>,
    pub ordinary: Option<String>,
    pub ordinary_proto: Vec<u8>,
    pub frame: Vec<u8>,
    pub json_frame: bool,
    pub read_back:
        Option<Result<Option<api_bones_stream::StreamControl>, api_bones_stream::MalformedControl>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(StreamControlWorld, refusals);

impl std::fmt::Debug for StreamControlWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamControlWorld").finish_non_exhaustive()
    }
}

/// The keepalive under test: the payload bytes a scenario holds, the scripted
/// server stream the reader reads, and what the reader got.
#[derive(Default, cucumber::World)]
pub struct StreamKeepaliveWorld {
    pub payload: Vec<u8>,
    pub fields: Option<buffa::UnknownFields>,
    pub verdict: Option<bool>,
    pub script: Vec<WatchItem>,
    pub keepalives: usize,
    pub received: Vec<String>,
    pub failure: Option<String>,
    pub options: Option<connectrpc::client::CallOptions>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(StreamKeepaliveWorld, refusals);

impl std::fmt::Debug for StreamKeepaliveWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamKeepaliveWorld")
            .finish_non_exhaustive()
    }
}

/// The consumer of a rotating stream opened through the SDK call entry.
#[derive(cucumber::World, Default)]
pub struct StreamRotationWorld {
    pub consumer: Consumer,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(StreamRotationWorld, refusals);

pub type WatchItem = Result<api_bones_contract_rust::WatchEvent, String>;

/// What a scripted stream of the consumer's open function yields.
pub type LegItem = Result<api_bones_contract_rust::WatchEvent, connectrpc::ConnectError>;

/// What the consumer reads off the call entry.
pub type WatchStream = futures_util::stream::BoxStream<
    'static,
    Result<api_bones_contract_rust::WatchEvent, api_bones_sdk::Error>,
>;

/// A runtime of the scenario's own, whose clock moves only as far as a step
/// takes it, whatever runtime the scenario itself runs on.
pub struct VirtualClock(Option<tokio::runtime::Runtime>);

impl Default for VirtualClock {
    fn default() -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .expect("a paused runtime starts");
        Self(Some(runtime))
    }
}

impl VirtualClock {
    /// Run the future `work` returns to completion on the scenario's runtime.
    pub fn run<T: Send, F: Future<Output = T>>(&self, work: impl FnOnce() -> F + Send) -> T {
        let runtime = self.0.as_ref().expect("the runtime lives until drop");
        std::thread::scope(|scope| scope.spawn(|| runtime.block_on(work())).join())
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

impl Drop for VirtualClock {
    fn drop(&mut self) {
        // The scenario is dropped inside the runner's runtime, where a runtime
        // cannot block on its own shutdown.
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// The stream control header one send carried, if any.
pub type SentHeader = Option<(String, String)>;

/// A consumer whose open function counts its calls, records the header each
/// send carries and returns scripted streams, first the stream the
/// consumer reads and then its replacement.
#[derive(Default)]
pub struct Consumer {
    /// Whether the response type carries the stream control field:
    /// `WatchEvent`, declared with `stream_controlled!`, when it does, and
    /// `PlainEvent` when it does not.
    pub declared: bool,
    /// Whether the compiler lets the response type open through
    /// `rotating_stream`.
    pub client_accepts: bool,
    /// One entry per open the call entry made: the stream control header the
    /// send carried, if any.
    pub opens: Arc<Mutex<Vec<SentHeader>>>,
    pub clock: Arc<VirtualClock>,
    /// When the stream was opened: the zero of the scenario's times.
    pub opened_at: Option<tokio::time::Instant>,
    /// Feeds the first stream, until it is ended.
    pub first: Option<tokio::sync::mpsc::UnboundedSender<LegItem>>,
    /// Feeds the replacement stream, until it is ended.
    pub replacement: Option<tokio::sync::mpsc::UnboundedSender<LegItem>>,
    /// Set once the client drops the first stream.
    pub first_closed: Arc<std::sync::atomic::AtomicBool>,
    /// Set once the client drops the replacement stream.
    pub replacement_closed: Arc<std::sync::atomic::AtomicBool>,
    /// What the consumer reads, when its response type is declared.
    pub stream: Option<WatchStream>,
    /// The id of each event the consumer has received, and whether the first
    /// stream was already closed when it arrived.
    pub received: Vec<(String, bool)>,
    /// The consumer's stream has ended.
    pub ended: bool,
}

impl std::fmt::Debug for StreamRotationWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamRotationWorld")
            .finish_non_exhaustive()
    }
}

/// The instance contract under test, as the descriptor set it compiles to.
#[derive(Default, cucumber::World)]
pub struct OverridableDefaultsWorld {
    pub source: String,
    /// The short name of the message under test.
    pub instance: String,
    pub pool: Option<prost_reflect::DescriptorPool>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(OverridableDefaultsWorld, refusals);

impl std::fmt::Debug for OverridableDefaultsWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverridableDefaultsWorld")
            .finish_non_exhaustive()
    }
}

type PagingStream = futures_util::stream::BoxStream<
    'static,
    Result<api_bones_page::Page<String>, api_bones_page::PageError>,
>;

/// A transport that adds the bearer of whoever `who` names, as a credential
/// owner does; the paged client above it never sees the credential.
#[derive(Clone)]
pub struct BearerTransport<T> {
    pub inner: T,
    pub who: Arc<Mutex<String>>,
}

impl<T: api_bones::connect::SendsThrough> api_bones::connect::SendsThrough for BearerTransport<T> {
    fn sends_through(&self, visit: &mut dyn FnMut(&dyn std::any::Any)) {
        self.inner.sends_through(visit);
    }
}

impl<T: ClientTransport> ClientTransport for BearerTransport<T> {
    type ResponseBody = T::ResponseBody;
    type Error = T::Error;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Self::ResponseBody>, Self::Error>> {
        let who = self.who.lock().expect("who").clone();
        request.headers_mut().insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_str(&format!("Bearer {who}")).expect("a header value"),
        );
        self.inner.send(request)
    }
}

/// What the list service saw of one list request.
#[derive(Clone, Debug)]
pub struct SeenListRequest {
    pub authorization: String,
    pub list_cache: String,
    pub if_none_match: String,
}

/// Set for the pass of a feature whose steps call the SDK core's raw entries in
/// place of the Rust Layer 2.
pub static THROUGH_RAW_ENTRIES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// A list-only service, the client that pages it and what they returned.
#[derive(cucumber::World)]
#[world(init = Self::new)]
pub struct UnbatchedPagingWorld {
    pub pages: Vec<Vec<u32>>,
    pub requests: Arc<std::sync::atomic::AtomicUsize>,
    /// The writes the journal service answered.
    pub writes: Arc<std::sync::atomic::AtomicUsize>,
    /// The entries the journal's write answered.
    pub written: Vec<u32>,
    pub server: Option<tokio::task::JoinHandle<()>>,
    pub items: Vec<u32>,
    pub refusal: Option<ConnectError>,
    pub who: Arc<Mutex<String>>,
    pub seen: Arc<Mutex<Vec<SeenListRequest>>>,
    pub config: Option<connectrpc::client::ClientConfig>,
    pub cache: Option<api_bones_page::RevisionCache>,
    pub replayed: usize,
    /// Set once the identity source of the client stops answering.
    pub source_down: Arc<std::sync::atomic::AtomicBool>,
    pub walk_failure: Option<api_bones_page::PageError>,
    /// The failure of a walk made through the raw list entry.
    pub raw_failure: Option<api_bones_sdk::Error>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(UnbatchedPagingWorld, refusals);

impl std::fmt::Debug for UnbatchedPagingWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnbatchedPagingWorld")
            .field("pages", &self.pages)
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

impl UnbatchedPagingWorld {
    fn new() -> Self {
        Self {
            refusals: Default::default(),
            pages: Vec::new(),
            requests: Arc::default(),
            writes: Arc::default(),
            written: Vec::new(),
            server: None,
            items: Vec::new(),
            refusal: None,
            who: Arc::default(),
            seen: Arc::default(),
            config: None,
            cache: None,
            replayed: 0,
            source_down: Arc::default(),
            walk_failure: None,
            raw_failure: None,
        }
    }
}

impl Drop for UnbatchedPagingWorld {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

/// The page iterator and the PostgreSQL-backed widget service it calls.
#[derive(cucumber::World)]
#[world(init = Self::new)]
pub struct PagingWorld {
    pub batch: BatchWorld,
    pub cache: api_bones_page::RevisionCache,
    pub identity: Arc<Mutex<String>>,
    pub retained: Vec<api_bones_page::Page<String>>,
    pub latest: Vec<api_bones_page::Page<String>>,
    pub reported_total: Option<api_bones_contract_rust::field_wire::Total>,
    pub total_page: Option<api_bones_page::Page<u32>>,
    pub revalidation_start: usize,
    /// The widget the list steps target; empty means the default parent.
    pub widget: String,
    pub remembered_revisions: HashMap<String, String>,
    pub seed: Option<api_bones_page::Page<String>>,
    pub seed_cursor: String,
    pub seed_request_count: usize,
    pub lock_after_first: bool,
    pub outage_page: Option<usize>,
    pub recovery_after: usize,
    pub failed_attempts: Arc<Mutex<Vec<connectrpc::ErrorCode>>>,
    pub paused: Option<PagingStream>,
    pub idempotency: Idempotency,
    pub items: Vec<String>,
    pub pages: Vec<Vec<String>>,
    pub revisions: Vec<String>,
    pub cursor_refusal: Option<connectrpc::ConnectError>,
    pub error: Option<api_bones_page::PageError>,
    /// Whether the stream was exhausted right after its last yielded value.
    pub ended: bool,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PagingWorld, refusals);

impl std::fmt::Debug for PagingWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PagingWorld")
            .field("items", &self.items)
            .field("pages", &self.pages)
            .finish_non_exhaustive()
    }
}

impl PagingWorld {
    fn new() -> Self {
        Self {
            refusals: Default::default(),
            batch: BatchWorld::new(),
            cache: api_bones_page::RevisionCache::default(),
            identity: Arc::new(Mutex::new("alice:org-a".into())),
            retained: Vec::new(),
            latest: Vec::new(),
            reported_total: None,
            total_page: None,
            revalidation_start: 0,
            widget: String::new(),
            remembered_revisions: HashMap::new(),
            seed: None,
            seed_cursor: String::new(),
            seed_request_count: 0,
            lock_after_first: false,
            outage_page: None,
            recovery_after: 0,
            failed_attempts: Arc::default(),
            paused: None,
            idempotency: Idempotency::NoSideEffects,
            items: Vec::new(),
            pages: Vec::new(),
            revisions: Vec::new(),
            cursor_refusal: None,
            error: None,
            ended: false,
        }
    }
}

/// The credential a caller of `org` presents: the identity the batch runtime
/// guards and the bearer token the widgets server reads the organization from.
/// Two tokens of one subject and organization are the same identity under
/// different credential headers.
pub type WidgetIssuers = Arc<Mutex<HashMap<String, Arc<quorum_chain_issuer::IssuerSubstrate>>>>;

pub async fn token_credential(
    issuers: &WidgetIssuers,
    subject: &str,
    org: &str,
) -> api_bones_batch::Credential {
    credential_for_scopes(issuers, subject, org, &["widgets:read"]).await
}

pub async fn writer_credential(
    issuers: &WidgetIssuers,
    subject: &str,
    org: &str,
) -> api_bones_batch::Credential {
    credential_for_scopes(issuers, subject, org, &["widgets:read", "widgets:write"]).await
}

async fn credential_for_scopes(
    issuers: &WidgetIssuers,
    subject: &str,
    org: &str,
    scopes: &[&str],
) -> api_bones_batch::Credential {
    let org_id = quorum_identity::OrgId::new(org);
    let issuer = issuers
        .lock()
        .expect("issuer registry")
        .entry(org.to_owned())
        .or_insert_with(|| {
            Arc::new(quorum_chain_issuer::IssuerSubstrate::with_keypair(
                org_id.clone(),
                quorum_chain_issuer::KeyPair::new(),
            ))
        })
        .clone();
    let token = quorum_workload_identity_issuer::canonical_claim_token(
        &quorum_identity::CredentialIssuer::platform("widgets"),
        &quorum_identity::PrincipalId::from_owned(subject.to_owned()),
        scopes,
        issuer.as_ref(),
        &org_id,
    )
    .await
    .expect("platform issuer signs widget credential");
    let token = quorum_workload_identity::encode_claim_token(&token);
    let claim =
        quorum_workload_identity::verify_canonical_claim_biscuit(&token, &issuer.public_key())
            .expect("issued credential has a verified identity");
    api_bones_batch::Credential {
        identity: api_bones_batch::Identity {
            subject: claim.principal().to_owned(),
            org: claim
                .org_id()
                .expect("signed organization")
                .as_str()
                .to_owned(),
        },
        headers: vec![(
            "authorization".to_owned(),
            format!("Bearer {token}").into_bytes(),
        )],
    }
}

/// One request the widgets server was asked.
#[derive(Debug, Clone, Default)]
pub struct WidgetRequest {
    /// The RPC's short name: `GetWidget`, `BatchGetWidgets`, ...
    pub rpc: &'static str,
    /// The ids (or the parent) the request asked for, in request order.
    pub ids: Vec<String>,
    pub cursor: String,
    pub page_size: Option<u32>,
    /// The `x-trace` header the request arrived with.
    pub trace: String,
    pub lane: String,
    /// The `connect-timeout-ms` header the request arrived with.
    pub timeout_ms: String,
    pub if_none_match: String,
    pub list_cache: String,
    pub encoded_len: usize,
}

/// A scripted whole-request failure.
#[derive(Debug, Clone)]
pub struct FailRule {
    /// The failure applies to the batch request carrying this id; any batch
    /// request when absent.
    pub carrying: Option<String>,
    pub code: connectrpc::ErrorCode,
    pub times: u32,
}

/// A barrier the widgets server holds every request at until the step opens it.
///
/// `arrived` gains a permit when a request reaches the server, `release` is
/// what a held request waits on, and `finished` gains a permit when a held
/// request's handler ends, whether it answered or was dropped.
pub struct Gate {
    pub arrived: tokio::sync::Semaphore,
    pub release: tokio::sync::Semaphore,
    pub finished: tokio::sync::Semaphore,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            arrived: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
            finished: tokio::sync::Semaphore::new(0),
        }
    }
}

impl Gate {
    /// Let every held and every later request through.
    pub fn open(&self) {
        self.release
            .add_permits(tokio::sync::Semaphore::MAX_PERMITS / 2);
    }
}

/// What the widgets server holds and is told to do, and what it has seen.
pub struct WidgetsData {
    /// (organization, id) to name.
    pub widgets: HashMap<(String, String), String>,
    /// (organization, widget id) to parts.
    pub parts: HashMap<(String, String), Vec<String>>,
    pub owners: HashMap<(String, String), String>,
    pub part_page_size: usize,
    pub authorization_fault: Option<(String, String)>,
    pub delay: std::time::Duration,
    /// When set, every request is held at the gate instead of waiting out `delay`.
    pub gate: Option<Arc<Gate>>,
    pub failures: Vec<FailRule>,
    pub reverse_answers: bool,
    pub truncate_answers: bool,
    /// The credential the caller's token source switches to when a batch
    /// request arrives.
    pub swap_on_batch: Option<api_bones_batch::Credential>,
    pub source_fails_on_batch: bool,
    pub source_fault_on_batch: Option<String>,
    pub in_flight: usize,
    pub max_in_flight: usize,
    /// Every request seen, in arrival order.
    pub seen: Vec<WidgetRequest>,
    /// The bearer token of every request that reached the server, in arrival
    /// order, the refused ones included.
    pub arrivals: Vec<String>,
    /// Bearer tokens the server refuses as unauthenticated.
    pub refused_credentials: Vec<String>,
    /// The server refuses every credential as unauthenticated.
    pub refuse_every_credential: bool,
}

impl Default for WidgetsData {
    fn default() -> Self {
        Self {
            widgets: HashMap::new(),
            parts: HashMap::new(),
            owners: HashMap::new(),
            part_page_size: 2,
            authorization_fault: None,
            delay: std::time::Duration::ZERO,
            gate: None,
            failures: Vec::new(),
            reverse_answers: false,
            truncate_answers: false,
            swap_on_batch: None,
            source_fails_on_batch: false,
            source_fault_on_batch: None,
            in_flight: 0,
            max_in_flight: 0,
            seen: Vec::new(),
            arrivals: Vec::new(),
            refused_credentials: Vec::new(),
            refuse_every_credential: false,
        }
    }
}

/// A running `WidgetsService` server on loopback.
pub struct WidgetsServed {
    pub task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub db: Arc<api_bones_contract_rust::widget_fixture::BatchDb>,
    pub address: std::net::SocketAddr,
    pub start: Arc<dyn Fn(connectrpc::BoundServer) -> tokio::task::JoinHandle<()> + Send + Sync>,
}

impl WidgetsServed {
    pub async fn stop(&self) {
        let task = self.task.lock().expect("server lifecycle").take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }

    pub async fn restart(&self) {
        let bound = connectrpc::Server::bind(self.address)
            .await
            .expect("same endpoint restarts");
        let mut task = self.task.lock().expect("server lifecycle");
        assert!(task.is_none(), "restart follows an actual stop");
        *task = Some((self.start)(bound));
    }
}

impl Drop for WidgetsServed {
    fn drop(&mut self) {
        if let Some(task) = self.task.lock().expect("server lifecycle").take() {
            task.abort();
        }
    }
}

/// What one group of a batch list delivered when the consumer read it to the
/// end.
#[derive(Debug, Clone)]
pub struct GroupRead {
    pub parent_id: String,
    pub items: Vec<String>,
    pub error: Option<ConnectError>,
}

/// The batch runtime under test, the connectrpc widgets server it calls over
/// the wire and what it returned.
pub type WidgetPartsCall = api_bones_page::ListCall<
    api_bones_contract_rust::ListWidgetPartsRequest,
    api_bones_contract_rust::ListWidgetPartsResponse,
>;

#[derive(cucumber::World)]
#[world(init = Self::new)]
pub struct BatchWorld {
    pub data: Arc<Mutex<WidgetsData>>,
    /// The credential the client's token source answers with.
    pub credential: Arc<Mutex<api_bones_batch::Credential>>,
    pub issuers: WidgetIssuers,
    pub source_failed: Arc<std::sync::atomic::AtomicBool>,
    /// What the token source answers when asked to renew the credential the
    /// server refused; taken by the first renewal.
    pub renewal: Arc<Mutex<Option<Result<api_bones_batch::Credential, ConnectError>>>>,
    /// The credential the source renews to, once a Given scripted it.
    pub renewed_to: Option<api_bones_batch::Credential>,
    /// How many times the source was asked to renew.
    pub renewals_asked: Arc<std::sync::atomic::AtomicUsize>,
    /// Set when the source claims no refusal as its credential's.
    pub disclaims: Arc<std::sync::atomic::AtomicBool>,
    pub metadata: Arc<Mutex<String>>,
    /// Installed as the credential once the first chunk has been delivered.
    pub after_first_chunk: Arc<Mutex<Option<api_bones_batch::Credential>>>,
    /// Every wire batch request the runtime reported ending.
    pub records: Arc<Mutex<Vec<api_bones_batch::BatchRecord>>>,
    pub served: Option<Arc<WidgetsServed>>,
    pub client: Option<
        api_bones_batch::Batched<
            api_bones_contract_rust::WidgetsServiceClient<api_bones_transport::HttpTransport>,
        >,
    >,
    /// Ids a Given generated, in order.
    pub generated: Vec<String>,
    pub results: Vec<Result<api_bones_contract_rust::GetWidgetResponse, ConnectError>>,
    /// What the platform clients built beside the scenario's own client
    /// received, in the order they were built.
    pub other_client_results: Vec<Result<api_bones_contract_rust::GetWidgetResponse, ConnectError>>,
    /// How many leading results belong to the first token's callers.
    pub first_token_calls: usize,
    pub batch_headers: api_bones_batch::CallHeaders,
    pub groups: Vec<GroupRead>,
    pub group_calls: Vec<Option<WidgetPartsCall>>,
    pub pending_batches: Vec<
        tokio::task::JoinHandle<
            Vec<Result<api_bones_contract_rust::GetWidgetResponse, ConnectError>>,
        >,
    >,
    pub continuation: Option<WidgetPartsCall>,
    pub continuation_identity: Option<api_bones_batch::Credential>,
    pub unbatched_widget: Option<Result<api_bones_contract_rust::GetWidgetResponse, ConnectError>>,
    pub malformed_batches: Vec<Vec<ConnectError>>,
    pub construction_refusal: Option<ConnectError>,
    pub whole_batch_error: Option<ConnectError>,
    pub provider_work: [usize; 2],
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(BatchWorld, refusals);

impl std::fmt::Debug for BatchWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchWorld")
            .field("results", &self.results.len())
            .field("groups", &self.groups.len())
            .finish_non_exhaustive()
    }
}

impl BatchWorld {
    pub(crate) fn new() -> Self {
        Self {
            refusals: Default::default(),
            data: Arc::default(),
            credential: Arc::default(),
            issuers: Arc::default(),
            source_failed: Arc::default(),
            renewal: Arc::default(),
            renewed_to: None,
            renewals_asked: Arc::default(),
            disclaims: Arc::default(),
            metadata: Arc::default(),
            after_first_chunk: Arc::default(),
            records: Arc::default(),
            served: None,
            client: None,
            generated: Vec::new(),
            results: Vec::new(),
            other_client_results: Vec::new(),
            first_token_calls: 0,
            batch_headers: api_bones_batch::CallHeaders::new(),
            groups: Vec::new(),
            group_calls: Vec::new(),
            pending_batches: Vec::new(),
            continuation: None,
            continuation_identity: None,
            unbatched_widget: None,
            malformed_batches: Vec::new(),
            construction_refusal: None,
            whole_batch_error: None,
            provider_work: [0; 2],
        }
    }
}

/// The peer a fleet client dials and what came of the call.
#[derive(Default, cucumber::World)]
pub struct FleetConnectBoundWorld {
    pub port: u16,
    pub plaintext: bool,
    /// The peer is addressed by a URL carrying userinfo, a path and a query.
    pub decorated: bool,
    pub peer: Option<tokio::task::JoinHandle<()>>,
    pub elapsed: Option<std::time::Duration>,
    pub failure: Option<ConnectError>,
    /// The trust a fleet client holds for a peer that presents its own
    /// certificate, and what that peer has seen.
    pub peer_trust: Option<Arc<connectrpc::rustls::ClientConfig>>,
    pub peer_accepts: Option<Arc<AcceptedConnections>>,
    /// The fleet client the workload keeps across its calls.
    pub kept_transport: Option<api_bones_transport::HttpTransport>,
    /// Connections the peer had accepted before the first call.
    pub accepts_at_first: usize,
    /// Connections the peer had accepted when the latest call began.
    pub accepts_at_call: usize,
    /// How the latest call of a kept client ended.
    pub call_outcome: Option<Result<(), ConnectError>>,
    /// How many events were recorded when the scenario's calls began; the
    /// scenario asserts only on events recorded after it.
    pub events_from: usize,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(FleetConnectBoundWorld, refusals);

impl std::fmt::Debug for FleetConnectBoundWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetConnectBoundWorld")
            .finish_non_exhaustive()
    }
}

/// The connections a peer has accepted.
#[derive(Default)]
pub struct AcceptedConnections {
    pub count: std::sync::atomic::AtomicUsize,
    /// Signalled when the second connection arrives.
    pub second: tokio::sync::Notify,
}

/// A TLS peer that answers every call, and ends its first connection with a
/// GOAWAY carrying `reason` once it has answered the first call.
pub struct GoawayPeer {
    pub port: u16,
    pub trust: Arc<connectrpc::rustls::ClientConfig>,
    pub accepted: Arc<AcceptedConnections>,
    pub task: tokio::task::JoinHandle<()>,
}

/// Starts a [`GoawayPeer`] whose certificate the returned trust accepts.
pub async fn spawn_goaway_peer(reason: h2::Reason) -> GoawayPeer {
    use connectrpc::rustls::{ClientConfig, RootCertStore, ServerConfig};
    use std::sync::atomic::Ordering;

    let _ = connectrpc::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).expect("cert");
    let cert = certified.cert.der().clone();
    let key =
        connectrpc::rustls::pki_types::PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());
    let mut server = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key.into())
        .expect("server config");
    server.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let mut roots = RootCertStore::empty();
    roots.add(cert).expect("root");
    let trust = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let accepted = Arc::new(AcceptedConnections::default());
    let seen = Arc::clone(&accepted);
    let task = tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let index = seen.count.fetch_add(1, Ordering::SeqCst);
            if index == 1 {
                seen.second.notify_one();
            }
            let acceptor = acceptor.clone();
            let ends_with = (index == 0).then_some(reason);
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(tcp).await {
                    answer_every_call(tls, ends_with).await;
                }
            });
        }
    });
    GoawayPeer {
        port,
        trust,
        accepted,
        task,
    }
}

/// Answers each request with an empty Connect response. After the first, the
/// connection ends with a GOAWAY carrying `ends_with`: a drain for
/// `NO_ERROR`, a refusal for any other code.
async fn answer_every_call<T>(io: T, mut ends_with: Option<h2::Reason>)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Ok(mut connection) = h2::server::handshake(io).await else {
        return;
    };
    while let Some(Ok((request, mut respond))) = connection.accept().await {
        let response = Response::builder()
            .status(200)
            .header("content-type", "application/proto")
            .body(())
            .expect("response");
        let _sent = respond.send_response(response, true);
        drop(request);
        match ends_with.take() {
            Some(h2::Reason::NO_ERROR) => connection.graceful_shutdown(),
            Some(code) => {
                // Lets the answer reach the client before the connection ends.
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(100),
                    connection.accept(),
                )
                .await;
                connection.abrupt_shutdown(code);
            }
            None => {}
        }
    }
}

/// Serves HTTP/2 on `listener` and cuts each connection once its request has
/// arrived, without answering.
pub fn spawn_resetting_peer(listener: tokio::net::TcpListener) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let arrived = Arc::new(tokio::sync::Notify::new());
            let signal = Arc::clone(&arrived);
            let connection = tokio::spawn(async move {
                let service = hyper::service::service_fn(move |_request| {
                    signal.notify_one();
                    std::future::pending::<
                        Result<
                            Response<http_body_util::Empty<bytes::Bytes>>,
                            std::convert::Infallible,
                        >,
                    >()
                });
                let _ =
                    hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
                        .serve_connection(hyper_util::rt::TokioIo::new(tcp), service)
                        .await;
            });
            arrived.notified().await;
            connection.abort();
        }
    })
}

/// The peer a fleet client dials and how far the failed call got.
#[derive(Default, cucumber::World)]
pub struct FailureReachWorld {
    pub port: u16,
    pub peer: Option<tokio::task::JoinHandle<()>>,
    pub reach: Option<api_bones::Reach>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(FailureReachWorld, refusals);

impl std::fmt::Debug for FailureReachWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FailureReachWorld").finish_non_exhaustive()
    }
}

/// The root certificate file an operator names and what the root store read
/// from it.
#[derive(Default, cucumber::World)]
pub struct RootStoreWorld {
    pub file: Option<std::path::PathBuf>,
    pub trusted: Option<usize>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RootStoreWorld, refusals);

impl std::fmt::Debug for RootStoreWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootStoreWorld").finish_non_exhaustive()
    }
}

/// The throttle-retry events a scenario's call emitted, as an operator's log
/// pipeline would read them.
#[derive(Debug, Clone)]
pub struct ThrottleEvents(Arc<Mutex<Vec<BTreeMap<String, String>>>>);

/// The events of the scenario now running; scenarios run one at a time.
pub static CURRENT: Mutex<Option<ThrottleEvents>> = Mutex::new(None);

impl Default for ThrottleEvents {
    /// The events of a new scenario, which the installed subscriber now feeds.
    fn default() -> Self {
        let events = Self(Arc::default());
        *CURRENT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(events.clone());
        events
    }
}

impl ThrottleEvents {
    /// The events recorded so far, in emission order.
    pub fn seen(&self) -> Vec<BTreeMap<String, String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

struct EventFields<'a>(&'a mut BTreeMap<String, String>);

impl tracing::field::Visit for EventFields<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn core::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ThrottleEvents {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != "api_bones::connect::throttle_retry" {
            return;
        }
        let mut fields = BTreeMap::new();
        event.record(&mut EventFields(&mut fields));
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(fields);
    }
}

/// The throttled service, the call sent to it and how the call ended.
#[derive(Debug, Default, cucumber::World)]
pub struct RateLimitWorld {
    /// The `x-request-id` the refusal names, if any.
    pub request_id: Option<String>,
    /// The throttle-retry events the call emitted.
    pub events: ThrottleEvents,
    pub idempotency: String,
    pub deadline_ms: Option<u64>,
    pub refused_attempts: usize,
    pub retry_after: Option<String>,
    /// Whether the server names the Retry-After in the trailers, not the headers.
    pub retry_after_in_trailers: bool,
    /// The `ErrorInfo` code the refusal carries in its details, if any.
    pub error_code: Option<String>,
    /// The content encoding the server compresses its refusals with, if any.
    pub refusal_encoding: Option<String>,
    pub arrivals: Arc<Mutex<Vec<std::time::Instant>>>,
    pub server: Option<tokio::task::JoinHandle<()>>,
    pub outcome: Option<Result<(), ConnectError>>,
    pub elapsed: std::time::Duration,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RateLimitWorld, refusals);

impl Drop for RateLimitWorld {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

/// The refusing service, the refused call and the wait a client read from it.
#[derive(Debug, Default, cucumber::World)]
pub struct RetryAfterWorld {
    /// The wait the service asks of the caller.
    pub wait: std::time::Duration,
    pub failure: Option<ConnectError>,
    /// What the client read: `Some(None)` is a read that found no wait.
    pub read: Option<Option<std::time::Duration>>,
    pub server: Option<tokio::task::JoinHandle<()>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RetryAfterWorld, refusals);

impl Drop for RetryAfterWorld {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

/// A CA the anchored-peer contract names, with the key it signs with.
pub struct AnchoredCa {
    pub cert: rcgen::Certificate,
    pub key: rcgen::KeyPair,
}

/// What an anchored peer saw of the callers that reached it.
#[derive(Default)]
pub struct PeerLog {
    pub connections: std::sync::atomic::AtomicUsize,
    pub full_handshakes: std::sync::atomic::AtomicUsize,
    pub resumed_handshakes: std::sync::atomic::AtomicUsize,
    /// The headers of every request that arrived.
    pub requests: Mutex<Vec<http::HeaderMap>>,
    /// Whether the peer shuts each connection down once a request arrived.
    pub close_after_call: std::sync::atomic::AtomicBool,
    /// The client leaf of every handshake that presented one.
    pub presented: Mutex<Vec<Vec<u8>>>,
    /// Whether the next request is answered only once `release` is notified.
    pub hold_next: std::sync::atomic::AtomicBool,
    pub release: tokio::sync::Notify,
}

/// A TLS HTTP/2 server on an ephemeral port that answers every request with 200
/// and logs what reached it.
pub struct AnchoredPeer {
    pub port: u16,
    pub log: Arc<PeerLog>,
    task: tokio::task::JoinHandle<()>,
}

impl AnchoredPeer {
    /// Serves `acceptor`'s certificate on `bind`.
    pub async fn start(bind: &str, acceptor: tokio_rustls::TlsAcceptor) -> Self {
        use std::sync::atomic::Ordering;

        let listener = tokio::net::TcpListener::bind((bind, 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let log = Arc::new(PeerLog::default());
        let serving = Arc::clone(&log);
        let task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                serving.connections.fetch_add(1, Ordering::SeqCst);
                let acceptor = acceptor.clone();
                let log = Arc::clone(&serving);
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let resumed = matches!(
                        tls.get_ref().1.handshake_kind(),
                        Some(connectrpc::rustls::HandshakeKind::Resumed)
                    );
                    let counter = if resumed {
                        &log.resumed_handshakes
                    } else {
                        &log.full_handshakes
                    };
                    counter.fetch_add(1, Ordering::SeqCst);
                    if let Some([leaf, ..]) = tls.get_ref().1.peer_certificates() {
                        log.presented.lock().expect("log").push(leaf.to_vec());
                    }
                    let shutdown = Arc::new(tokio::sync::Notify::new());
                    let signal = Arc::clone(&shutdown);
                    let service = hyper::service::service_fn(move |request: Request<_>| {
                        log.requests
                            .lock()
                            .expect("log")
                            .push(request.headers().clone());
                        if log.close_after_call.load(Ordering::SeqCst) {
                            signal.notify_one();
                        }
                        let held = log
                            .hold_next
                            .swap(false, Ordering::SeqCst)
                            .then(|| Arc::clone(&log));
                        // A unary call of a generated client is answered with
                        // an empty message.
                        let message = request
                            .headers()
                            .get(http::header::CONTENT_TYPE)
                            .filter(|kind| *kind == "application/proto")
                            .cloned();
                        async move {
                            if let Some(log) = held {
                                log.release.notified().await;
                            }
                            let body: &[u8] = if message.is_some() { b"" } else { b"ok" };
                            let mut response = Response::new(http_body_util::Full::new(
                                bytes::Bytes::from_static(body),
                            ));
                            if let Some(kind) = message {
                                response
                                    .headers_mut()
                                    .insert(http::header::CONTENT_TYPE, kind);
                            }
                            Ok::<_, std::convert::Infallible>(response)
                        }
                    });
                    let connection = hyper::server::conn::http2::Builder::new(
                        hyper_util::rt::TokioExecutor::new(),
                    )
                    .serve_connection(hyper_util::rt::TokioIo::new(tls), service);
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = connection.as_mut() => {}
                        () = shutdown.notified() => {
                            connection.as_mut().graceful_shutdown();
                            let _ = connection.await;
                        }
                    }
                });
            }
        });
        Self { port, log, task }
    }

    /// Accepts connections on `bind` and never says a byte on them.
    pub async fn silent(bind: &str) -> Self {
        let listener = tokio::net::TcpListener::bind((bind, 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let task = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((tcp, _)) = listener.accept().await {
                held.push(tcp);
            }
        });
        let log = Arc::default();
        Self { port, log, task }
    }
}

impl Drop for AnchoredPeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The CAs and peers of an anchored-peer scenario, the caller's anchored
/// transport and how its calls ended.
#[derive(Default, cucumber::World)]
pub struct AnchoredPeerWorld {
    pub cas: HashMap<String, AnchoredCa>,
    pub identities: HashMap<String, api_bones_transport::ClientIdentity>,
    pub peers: HashMap<String, AnchoredPeer>,
    pub transport: Option<api_bones_transport::HttpTransport>,
    /// Whether the generated client's layers include a preconditioned one.
    pub preconditioned: bool,
    /// The environment of the scenario's generated client.
    pub env: Option<api_bones_sdk::call::CallEnv>,
    pub built: Option<Result<(), ConnectError>>,
    pub outcomes: Vec<Result<u16, ConnectError>>,
    /// The refusal of a generated call that never reached its client.
    pub unsent: Option<api_bones_sdk::Error>,
    /// How often the scenario's peer policy was asked for its accepted set.
    pub policy_asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The issuing intermediate of a peer and the decoy presented beside it.
    pub decoyed: Option<[Vec<u8>; 2]>,
    /// Each chain the scenario's scope rule was shown.
    pub policy_chains: std::sync::Arc<std::sync::Mutex<Vec<Vec<Vec<u8>>>>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(AnchoredPeerWorld, refusals);

impl std::fmt::Debug for AnchoredPeerWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchoredPeerWorld").finish_non_exhaustive()
    }
}

static BINDINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The binding of the platform socket this process holds, and where.
fn bound_socket() -> std::sync::MutexGuard<'static, Option<(u64, std::path::PathBuf)>> {
    static BOUND: std::sync::Mutex<Option<(u64, std::path::PathBuf)>> = std::sync::Mutex::new(None);
    BOUND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Refuses to run over a socket this process did not bind.
pub fn assert_no_workload_api(socket: &std::path::Path) {
    assert!(
        std::fs::symlink_metadata(socket).is_err(),
        "a real Workload API is present at {}",
        socket.display()
    );
}

/// The SPIFFE Workload API on a unix socket: `FetchX509SVID` streams the SVID
/// current now and each one rotated in after it.
pub struct WorkloadApi {
    current: tokio::sync::watch::Sender<bytes::Bytes>,
    task: tokio::task::JoinHandle<()>,
    binding: u64,
}

impl WorkloadApi {
    /// The gRPC message of an `X509SVIDResponse` holding one SVID.
    pub fn response(id: &str, leaf: &[u8], key: &[u8], bundle: &[u8]) -> Vec<u8> {
        fn field(out: &mut Vec<u8>, number: u8, value: &[u8]) {
            out.push((number << 3) | 2);
            let mut length = value.len();
            while length >= 0x80 {
                out.push((length & 0x7f) as u8 | 0x80);
                length >>= 7;
            }
            out.push(length as u8);
            out.extend_from_slice(value);
        }
        let mut svid = Vec::new();
        field(&mut svid, 1, id.as_bytes());
        field(&mut svid, 2, leaf);
        field(&mut svid, 3, key);
        field(&mut svid, 4, bundle);
        let mut message = Vec::new();
        field(&mut message, 1, &svid);
        let length = u32::try_from(message.len()).expect("length");
        let mut framed = vec![0];
        framed.extend_from_slice(&length.to_be_bytes());
        framed.extend(message);
        framed
    }

    pub fn start(socket: &std::path::Path, first: Vec<u8>) -> Self {
        let directory = socket.parent().expect("the socket has a directory");
        std::fs::create_dir_all(directory).unwrap_or_else(|error| {
            panic!(
                "create {}, which takes a root test runner: {error}",
                directory.display()
            )
        });
        let mut bound = bound_socket();
        if bound.is_none() {
            assert_no_workload_api(socket);
        } else {
            let _ = std::fs::remove_file(socket);
        }
        let listener = tokio::net::UnixListener::bind(socket).expect("bind the Workload API");
        let binding = BINDINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *bound = Some((binding, socket.to_owned()));
        drop(bound);
        let (current, watched) = tokio::sync::watch::channel(bytes::Bytes::from(first));
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let watched = watched.clone();
                tokio::spawn(async move {
                    let Ok(mut connection) = h2::server::handshake(stream).await else {
                        return;
                    };
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        let served = request.uri().path().ends_with("/FetchX509SVID");
                        let response = Response::builder()
                            .status(if served { 200 } else { 404 })
                            .header("content-type", "application/grpc")
                            .body(())
                            .expect("response");
                        let Ok(mut body) = respond.send_response(response, !served) else {
                            continue;
                        };
                        if !served {
                            continue;
                        }
                        let mut watched = watched.clone();
                        tokio::spawn(async move {
                            loop {
                                let message = watched.borrow_and_update().clone();
                                if body.send_data(message, false).is_err()
                                    || watched.changed().await.is_err()
                                {
                                    return;
                                }
                            }
                        });
                    }
                });
            }
        });
        Self {
            current,
            task,
            binding,
        }
    }

    pub fn rotate(&self, next: Vec<u8>) {
        self.current.send_replace(bytes::Bytes::from(next));
    }
}

impl Drop for WorkloadApi {
    fn drop(&mut self) {
        self.task.abort();
        // A later start may hold the path by now; only that one unlinks it.
        let mut bound = bound_socket();
        if let Some((_, socket)) = bound.take_if(|(binding, _)| *binding == self.binding) {
            let _ = std::fs::remove_file(socket);
        }
    }
}

/// The Workload API and peers of an ambient-transport scenario, the caller's
/// transport and how its last call ended.
#[derive(Default, cucumber::World)]
pub struct AmbientPeerWorld {
    /// The environment of the scenario's generated client.
    pub env: Option<api_bones_sdk::call::CallEnv>,
    pub ca: Option<AnchoredCa>,
    /// The DER, back to back, of the bundle's roots besides `ca`.
    pub other_roots: Vec<u8>,
    pub api: Option<WorkloadApi>,
    /// The DER leaf of each SVID the scenario issued, by SPIFFE ID.
    pub svids: HashMap<String, Vec<u8>>,
    pub rotated: Option<Vec<u8>>,
    pub peers: HashMap<String, AnchoredPeer>,
    /// The identity the scenario's peer policy accepts.
    pub accepts: String,
    /// The caller identity of every ask of the policy.
    pub asked: Arc<Mutex<Vec<Option<String>>>>,
    pub transport: Option<api_bones_transport::HttpTransport>,
    /// A transport built apart from `transport`, from the same policy.
    pub second_transport: Option<api_bones_transport::HttpTransport>,
    pub outcome: Option<Result<u16, ConnectError>>,
    /// The SPIFFE ID the transport last named as its own.
    pub own_id: Option<String>,
    /// The call a peer is holding the answer of.
    pub held: Option<(String, tokio::task::JoinHandle<Result<u16, ConnectError>>)>,
    /// The lifetime of the SVIDs the scenario issues, when it names one.
    pub lifetime: Option<std::time::Duration>,
    /// Whether the SVIDs the scenario issues have already expired.
    pub expired: bool,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(AmbientPeerWorld, refusals);

impl std::fmt::Debug for AmbientPeerWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmbientPeerWorld").finish_non_exhaustive()
    }
}

/// The public RPCs a scenario declares, and whether the one read back
/// declares `bones.v1.docs_public`.
#[derive(Debug, Default, cucumber::World)]
pub struct DocsPublicWorld {
    pub source: String,
    pub documented: Option<bool>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(DocsPublicWorld, refusals);

/// The requirement oneof a scenario declares, and the factory each of its
/// cases names once read back.
#[derive(Debug, Default, cucumber::World)]
pub struct RequestGuardFactoriesWorld {
    pub cases: String,
    pub factories: Option<std::collections::BTreeMap<String, Option<String>>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RequestGuardFactoriesWorld, refusals);

/// The message fields a scenario declares, and whether each is left out of
/// printed output once read back.
#[derive(Debug, Default, cucumber::World)]
pub struct PrintRedactionWorld {
    pub fields: String,
    pub omitted: Option<std::collections::BTreeMap<String, bool>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PrintRedactionWorld, refusals);

/// The contract a scenario declares, and the scopes its method's rule requires
/// and admits once read back.
#[derive(Debug, Default, cucumber::World)]
pub struct AdmittedScopesWorld {
    pub source: String,
    pub requires: Vec<String>,
    pub admits: Vec<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(AdmittedScopesWorld, refusals);

/// The contract a scenario declares, and what its method's rule says once read
/// back. `None` until then, so no scenario passes on a default.
#[derive(Debug, Default, cucumber::World)]
pub struct OwnerRelayedPersonWorld {
    pub source: String,
    pub requires: Vec<String>,
    pub consumer_permission: Option<String>,
    pub owner_relayed_person: Option<bool>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(OwnerRelayedPersonWorld, refusals);

/// The contract a scenario declares, its descriptors once compiled and what
/// the declaration check answers.
#[derive(Default, cucumber::World)]
pub struct AutomationResolversWorld {
    pub source: String,
    pub pool: Option<prost_reflect::DescriptorPool>,
    pub outcome:
        Option<Result<api_bones_automation::CheckedSurface, api_bones_automation::CompileError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(AutomationResolversWorld, refusals);

impl std::fmt::Debug for AutomationResolversWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutomationResolversWorld")
            .finish_non_exhaustive()
    }
}

/// The contract a scenario declares and what the release compiler answers.
#[derive(Default, cucumber::World)]
pub struct TaskHandlesWorld {
    pub source: String,
    pub outcome: Option<Result<Vec<u8>, api_bones_automation::CompileError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(TaskHandlesWorld, refusals);

impl std::fmt::Debug for TaskHandlesWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskHandlesWorld").finish_non_exhaustive()
    }
}

/// The contract a scenario declares, and its descriptors once compiled.
#[derive(Debug, Default, cucumber::World)]
pub struct AgentDisclosureWorld {
    pub source: String,
    /// The field's declaration, once the contract is compiled and read.
    pub field: Option<Option<api_bones_protos::agent_disclosure::FieldDisclosure>>,
    /// The permission's disclosure copy, once the contract is compiled and read.
    pub permission: Option<Option<api_bones_protos::agent_disclosure::PermissionDisclosure>>,
    /// Whether the tool is additive, once the contract is compiled and read.
    pub additive: Option<bool>,
    /// The compiler's error chain, when the contract was refused.
    pub refusal: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(AgentDisclosureWorld, refusals);

/// The message fields a scenario declares, and whether each is marked for
/// translation once read back.
#[derive(Debug, Default, cucumber::World)]
pub struct TranslatableFieldsWorld {
    pub fields: String,
    pub translatable: Option<std::collections::BTreeMap<String, bool>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(TranslatableFieldsWorld, refusals);

/// The contract a scenario declares and the shared message its field is
/// typed with, once read back.
#[derive(Debug, Default, cucumber::World)]
pub struct SharedValueTypesWorld {
    pub source: String,
    pub shape: Option<prost_reflect::MessageDescriptor>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(SharedValueTypesWorld, refusals);

/// The state asked about and the answer the catalog gave.
#[derive(Debug, Default, cucumber::World)]
pub struct StateCatalogWorld {
    pub state: String,
    /// `Some(None)` is an answer of no phrase.
    pub phrase: Option<Option<&'static str>>,
    pub check: Option<Result<(), Vec<api_bones_i18n::states::StateIssue>>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(StateCatalogWorld, refusals);

/// The fault peer of a socket-facts scenario, the transport that calls it and
/// how the call ended.
#[derive(Default, cucumber::World)]
pub struct WireFactsWorld {
    pub pki: Option<api_bones_wasm_test_server::fault::Pki>,
    pub peer: Option<api_bones_wasm_test_server::fault::FaultPeer>,
    pub addr: Option<std::net::SocketAddr>,
    pub base_url: String,
    pub transport: Option<api_bones_transport::HttpTransport>,
    pub stream: Option<api_bones_sdk::Stream<()>>,
    pub outcome: Option<Result<(), api_bones_sdk::Error>>,
    /// The facts a scenario states outright.
    pub given: Option<api_bones_transport::WireFacts>,
    /// The log line rendered from `given`.
    pub line: Option<String>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(WireFactsWorld, refusals);

/// The env of a caller whose source disclaims every refusal, the server that
/// refuses it, and what a refused call left behind.
#[derive(Default, cucumber::World)]
pub struct CallRefusalWorld {
    /// The caller's env, not yet bound to the server.
    pub env: Option<api_bones_sdk::call::CallEnv>,
    pub base_url: String,
    pub sends: Arc<std::sync::atomic::AtomicUsize>,
    pub renewals: Arc<std::sync::atomic::AtomicUsize>,
    pub told: Arc<std::sync::atomic::AtomicUsize>,
    pub cache: api_bones_page::RevisionCache,
    pub outcome: Option<Result<(), api_bones_sdk::Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(CallRefusalWorld, refusals);

impl std::fmt::Debug for CallRefusalWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallRefusalWorld").finish_non_exhaustive()
    }
}

/// The raw client of a scenario, and what its one call answered: the message
/// of a unary call, or every message of a stream.
#[derive(Default, cucumber::World)]
pub struct RawCallWorld {
    pub client: Option<api_bones_connect_l2::raw::RawClient>,
    pub outcome: Option<Result<Vec<bytes::Bytes>, api_bones_sdk::Error>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RawCallWorld, refusals);

impl std::fmt::Debug for RawCallWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawCallWorld").finish_non_exhaustive()
    }
}

/// When each call reached a server.
pub type Arrivals = Arc<Mutex<Vec<std::time::Instant>>>;

/// One client's env, the servers it calls, and how its calls ended.
#[derive(Default, cucumber::World)]
pub struct RetryBudgetWorld {
    pub env: Option<api_bones_sdk::call::CallEnv>,
    pub first: Arrivals,
    pub first_url: String,
    pub second: Arrivals,
    pub second_url: String,
    pub waiting: Option<tokio::task::JoinHandle<Result<(), api_bones_sdk::Error>>>,
    pub outcomes: Vec<Result<(), api_bones_sdk::Error>>,
    /// The throttle retry transport of the waiting call.
    pub transport:
        Option<api_bones::connect::ThrottleRetryTransport<api_bones_transport::HttpTransport>>,
    /// The retry state of the waiting call's throttle retry transport.
    pub retry_state: Option<api_bones::connect::RetryState>,
    /// The sends the first server had seen before the When.
    pub earlier_sends: usize,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(RetryBudgetWorld, refusals);

impl std::fmt::Debug for RetryBudgetWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetryBudgetWorld").finish_non_exhaustive()
    }
}

/// What the loopback server of the read-sharing scenarios counts and holds.
/// The server answers a request only once the gate is open.
#[derive(Clone)]
pub struct ReadServer {
    /// The requests that reached the server, reads and writes alike.
    pub requests: Arc<std::sync::atomic::AtomicUsize>,
    /// The requests whose handler ended before it answered: the requests the
    /// client dropped on the wire.
    pub abandoned: Arc<std::sync::atomic::AtomicUsize>,
    /// The widget ids the server refuses as not found.
    pub missing: Arc<Mutex<std::collections::BTreeSet<String>>>,
    /// Whether the server answers the requests it holds.
    pub gate: Arc<tokio::sync::watch::Sender<bool>>,
}

impl Default for ReadServer {
    fn default() -> Self {
        Self {
            requests: Arc::default(),
            abandoned: Arc::default(),
            missing: Arc::default(),
            gate: Arc::new(tokio::sync::watch::channel(false).0),
        }
    }
}

/// One read of a widget the caller started and has not yet collected.
pub struct ReadCall {
    /// The widget the read asked for.
    pub id: String,
    pub task:
        tokio::task::JoinHandle<Result<api_bones_test_service_l2::Widget, api_bones_sdk::Error>>,
}

/// The client under test, the server it calls and the calls in flight.
#[derive(Default, cucumber::World)]
pub struct ReadCoalescingWorld {
    pub server: ReadServer,
    pub serving: Option<tokio::task::JoinHandle<()>>,
    pub client: Option<api_bones_test_service_l2::WidgetsClient>,
    /// The reads started, in the order they were started.
    pub reads: Vec<ReadCall>,
    /// The writes started, in the order they were started.
    pub writes: Vec<tokio::task::JoinHandle<Result<(), api_bones_sdk::Error>>>,
    /// The person the next call is made as; empty names the default caller.
    pub caller: Arc<Mutex<String>>,
    /// The answers of the reads, in the order the reads were started, each
    /// with the widget it asked for.
    pub answers: Vec<(
        String,
        Result<api_bones_test_service_l2::Widget, api_bones_sdk::Error>,
    )>,
    /// The answers of the writes, in the order the writes were started.
    pub written: Vec<Result<(), api_bones_sdk::Error>>,
    /// The outcomes of the reads whose reader stopped waiting after a time:
    /// an error when the reader gave up before the answer.
    pub given_up: Vec<
        Result<
            Result<api_bones_test_service_l2::Widget, api_bones_sdk::Error>,
            tokio::time::error::Elapsed,
        >,
    >,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(ReadCoalescingWorld, refusals);

impl Drop for ReadCoalescingWorld {
    fn drop(&mut self) {
        for read in &self.reads {
            read.task.abort();
        }
        for write in &self.writes {
            write.abort();
        }
        if let Some(serving) = self.serving.take() {
            serving.abort();
        }
    }
}

impl std::fmt::Debug for ReadCoalescingWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadCoalescingWorld")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for WireFactsWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireFactsWorld").finish_non_exhaustive()
    }
}

/// Organization field, idempotency key field and bits of work, by RPC.
pub type IndexedPublicWrites =
    std::collections::HashMap<String, api_bones::connect::public_write::WritePolicy>;

/// The submission under proof, the refusal under reading and what the core answered.
#[derive(Debug, Default, cucumber::World)]
pub struct PublicWriteCoreWorld {
    pub rpc: String,
    pub organization: String,
    pub idempotency_key: String,
    pub header: Option<String>,
    pub detail: Vec<u8>,
    pub connect_code: String,
    pub detail_type: String,
    /// The host's clock, in unix seconds, before and after a proof made without a time.
    pub clock: (u64, u64),
    /// Work and clock of the demand read; `Some(None)` is a read that found none.
    pub demand: Option<Option<(u32, u64)>>,
    pub keys: Vec<String>,
    /// The `methods` of the policy document under test.
    pub policy_methods: Vec<serde_json::Value>,
    /// The `schemaVersion` of the policy document, when it is not the current one.
    pub policy_schema: Option<u64>,
    /// The methods the core indexed from the policy document, by RPC.
    pub indexed: Option<IndexedPublicWrites>,
    /// Why the core refused the policy document.
    pub schema_refusal: Option<api_bones::connect::UnsupportedPolicySchema>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PublicWriteCoreWorld, refusals);

/// One request as the anonymous write lane received it.
#[derive(Debug, Clone)]
pub struct LaneRequest {
    pub method: http::Method,
    pub url: String,
    pub headers: http::HeaderMap,
    pub body: bytes::Bytes,
}

/// The public write transport under test, what its lane answers and what it saw.
#[derive(Debug, Default, cucumber::World)]
pub struct PublicWriteWorld {
    pub base: String,
    /// The `publicWrite` declaration of `Join`, as the generated policy states it.
    pub declared: String,
    /// Method entries the policy declares beside `Join`.
    pub beside: Vec<String>,
    /// Headers the caller's client sends by default, whatever the lane should see.
    pub caller_headers: Vec<(String, String)>,
    /// The organization the caller's request names; empty names none.
    pub organization: String,
    /// The idempotency key the caller chose; empty leaves it to the transport.
    pub chosen_key: String,
    /// The policy's `schemaVersion`, when it is not the current one.
    pub schema: Option<u64>,
    /// Why building the transport's policy index was refused.
    pub schema_refusal: Option<api_bones::connect::UnsupportedPolicySchema>,
    /// Status, content type and body per request, in order; the last repeats.
    pub answers: Vec<(u16, &'static str, String)>,
    pub unreachable: bool,
    pub sent: Arc<Mutex<Vec<LaneRequest>>>,
    pub outcome: Option<Result<(), ConnectError>>,
    /// Refusals recorded by attempt steps and not yet asserted.
    pub refusals: brefwiz_cucumber_steps::Refusals,
}

brefwiz_cucumber_steps::refusal_ledger!(PublicWriteWorld, refusals);

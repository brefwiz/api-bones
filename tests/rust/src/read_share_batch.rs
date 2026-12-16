// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Identical shared reads whose send is a batched Get reach the batch
//! coalescer once, over the test contract's widgets service.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use api_bones::connect::Idempotency;
use api_bones_batch::{
    Batched, Boxed, CallHeaders, Coalescer, Credential, CredentialAsk, CredentialNeutralClient,
    CredentialSource, GetPlan, Identity, WireResults,
};
use api_bones_sdk::Error;
use api_bones_sdk::call::CallEnv;
use connectrpc::ConnectError;
use connectrpc::client::CallOptions;

/// The credential of `subject`, with a token numbered `token`.
fn credential(subject: &str, token: usize) -> Credential {
    Credential {
        identity: Identity {
            subject: subject.to_owned(),
            org: "org".to_owned(),
        },
        headers: vec![(
            "authorization".to_owned(),
            format!("Bearer {token}").into_bytes(),
        )],
    }
}

/// A source that answers every read with `read`.
fn fixed(
    read: impl Fn() -> Result<Credential, ConnectError> + Send + Sync + 'static,
) -> impl CredentialSource {
    move |_: CredentialAsk| {
        let answer = read();
        async move { answer }
    }
}

fn at(env: &CallEnv, base_url: &str) -> CallEnv {
    env.at(base_url).expect("a URI").1
}

/// The batch glue of the test contract's widgets: the generated client's
/// descriptor and service, over a configuration no request is ever sent on.
struct Widgets(connectrpc::client::ClientConfig);

impl CredentialNeutralClient for Widgets {
    fn batch_client_config(&self) -> &connectrpc::client::ClientConfig {
        &self.0
    }

    fn batch_client_descriptor(&self) -> &[u8] {
        api_bones_test_service_l2::DESCRIPTOR
    }

    fn batch_client_service(&self) -> &str {
        api_bones_test_service_l2::WIDGETS
    }
}

/// What reached the wire of the batch runtime.
#[derive(Default)]
struct Wired {
    singles: AtomicUsize,
    batches: AtomicUsize,
}

/// The coalescer of `GetWidget` over `batched`: a lone Get is sent as the
/// single RPC, which answers once `gate` is given a permit.
fn widget_coalescer(
    batched: &Batched<Widgets>,
    wired: &Arc<Wired>,
    gate: &Arc<tokio::sync::Semaphore>,
) -> Arc<Coalescer<String, (), u32>> {
    let (single_wired, batch_wired, gate) =
        (Arc::clone(wired), Arc::clone(wired), Arc::clone(gate));
    batched.__coalescer("contract.v1.WidgetsService/GetWidget", move |wire| {
        Coalescer::new(
            GetPlan {
                single_method: "contract.v1.WidgetsService/GetWidget",
                batch_method: "contract.v1.WidgetsService/BatchGetWidgets",
                single: Arc::new(move |_id: String, _options: CallOptions| -> Boxed<Result<u32, ConnectError>> {
                    single_wired.singles.fetch_add(1, Ordering::SeqCst);
                    let gate = Arc::clone(&gate);
                    Box::pin(async move {
                        gate.acquire().await.expect("the gate stays open").forget();
                        Ok(7)
                    })
                }),
                batch: Arc::new(move |_: (), _ids: Vec<String>, _options: CallOptions| -> Boxed<Result<WireResults<String, u32>, ConnectError>> {
                    batch_wired.batches.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { Err(ConnectError::internal("no batch was expected")) })
                }),
                id_of: |id| id.clone(),
                set_id: |get, id| id.clone_into(get),
                encode_cleared: |_| Vec::new(),
                to_template: |_| (),
                template_bytes: |_| 0,
            },
            wire,
        )
    })
}

/// A read of widget `id` through the Layer 2 shape of a batched client: the
/// shared call whose send hands its single Get to the batch coalescer.
async fn batched_read(
    env: &CallEnv,
    coalescer: &Arc<Coalescer<String, (), u32>>,
    sends: &Arc<AtomicUsize>,
    id: &str,
) -> Result<u32, Error> {
    let request = buffa_types::google::protobuf::StringValue {
        value: id.to_owned(),
        ..Default::default()
    };
    let (coalescer, sends, id) = (Arc::clone(coalescer), Arc::clone(sends), id.to_owned());
    env.call(api_bones_test_service_l2::WIDGETS, "GetWidget")
        .unary_shared(
            Idempotency::NoSideEffects,
            api_bones_test_service_l2::DESCRIPTOR,
            &request,
            move |_attempt| {
                sends.fetch_add(1, Ordering::SeqCst);
                let (coalescer, id) = (Arc::clone(&coalescer), id.clone());
                async move { coalescer.get(id, CallHeaders::new()).await }
            },
        )
        .await
}

#[tokio::test]
async fn identical_reads_whose_send_is_a_batched_get_reach_the_batch_coalescer_once() {
    let steady_source = || fixed(|| Ok(credential("a", 0)));
    let env = at(&CallEnv::new(steady_source()), "http://widgets.example");
    let batched = Batched::new(
        Widgets(connectrpc::client::ClientConfig::new(
            "http://127.0.0.1:1".parse().expect("a loopback uri"),
        )),
        steady_source(),
    )
    .expect("the contract's widgets are batchable");
    let wired = Arc::new(Wired::default());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let coalescer = widget_coalescer(&batched, &wired, &gate);
    let sends = Arc::new(AtomicUsize::new(0));

    let release = async {
        // The reads are all on the wire once the batch runtime has been sent
        // the one Get; the yields let the others join it first.
        while wired.singles.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        gate.add_permits(1);
    };
    let (first, second, third, ()) = tokio::join!(
        batched_read(&env, &coalescer, &sends, "w1"),
        batched_read(&env, &coalescer, &sends, "w1"),
        batched_read(&env, &coalescer, &sends, "w1"),
        release,
    );

    for answer in [first, second, third] {
        assert_eq!(answer.expect("answered"), 7);
    }
    assert_eq!(
        sends.load(Ordering::SeqCst),
        1,
        "the three reads ran one send"
    );
    assert_eq!(
        wired.singles.load(Ordering::SeqCst),
        1,
        "the batch coalescer was sent one Get"
    );
    assert_eq!(wired.batches.load(Ordering::SeqCst), 0);
}

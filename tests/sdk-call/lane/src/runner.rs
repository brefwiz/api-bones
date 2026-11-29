// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The runner of the Rust steps: the contract the foreign lane must carry and
//! the run a harness starts.

use std::future::Future;

use api_bones_sdk_testkit::{Contract, RunConfig, RunFuture, Runner, Shape, register_runner};

/// The stack the steps run on: a deep step future (a retried call inside a
/// joined batch inside a scenario) overflows the default of a spawned thread.
const STACK: usize = 16 * 1024 * 1024;

/// The exports of the test service's Layer 2, as the emitter wrote them.
const METHODS: &str = include_str!("../../../../api-bones-test-service-sdk-ts/l2-methods.json");

/// The contract `methods` (the content of `l2-methods.json`) declares.
///
/// # Errors
/// What is wrong with the document: it does not parse, has no methods, or
/// declares an export without a name or of a kind the lane cannot carry.
pub fn contract_of(methods: &str) -> Result<Contract, String> {
    let document: serde_json::Value = serde_json::from_str(methods)
        .map_err(|error| format!("l2-methods.json does not parse: {error}"))?;
    let methods = document["methods"]
        .as_array()
        .ok_or_else(|| "l2-methods.json has no `methods` list".to_owned())?;
    let exports = methods
        .iter()
        .map(|method| {
            let export = method["export"]
                .as_str()
                .ok_or_else(|| format!("a method of l2-methods.json has no export: {method}"))?;
            let shape = match method["kind"].as_str() {
                Some("unary" | "sync") => Shape::Await,
                Some("list") => Shape::List,
                Some("batch") => Shape::Batch,
                Some("stream") => Shape::Stream,
                other => return Err(format!("export {export} is of kind {other:?}")),
            };
            Ok((export.to_owned(), shape))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Contract::new(exports))
}

/// The contract of the test service's Layer 2.
///
/// # Errors
/// See [`contract_of`].
pub fn contract() -> Result<Contract, String> {
    contract_of(METHODS)
}

/// A run of `steps` on a thread of its own, with the stack the steps need and
/// a multi-threaded runtime, so the harness's runtime never hosts a step. The
/// run passes when `steps` resolves to `true`; a steps future that panics, a
/// runtime that does not start and a thread that does not spawn all fail it.
#[must_use = "the run happens as the future is polled"]
pub fn on_big_stack<F, Fut>(steps: F) -> RunFuture
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = bool>,
{
    let (done, result) = tokio::sync::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("sdk-lane-steps".to_owned())
        .stack_size(STACK)
        .spawn(move || {
            let passed = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_or_else(
                    |error| {
                        eprintln!("the runtime of the steps did not start: {error}");
                        false
                    },
                    |runtime| runtime.block_on(steps()),
                );
            let _ = done.send(passed);
        });
    if let Err(error) = spawned {
        eprintln!("the thread of the steps did not spawn: {error}");
    }
    Box::pin(async move { result.await.unwrap_or(false) })
}

/// The runner of the sdk-call steps.
///
/// # Errors
/// See [`contract_of`].
pub fn runner() -> Result<Runner, String> {
    Ok(Runner::new(contract()?, |RunConfig { features, tags }| {
        on_big_stack(move || api_bones_sdk_call_contract_rust::run(features, tags))
    }))
}

/// Registers the runner a harness starts; `false` when one was registered
/// before.
///
/// # Panics
/// When the embedded `l2-methods.json` is not a contract; a test holds it.
#[must_use]
pub fn register() -> bool {
    register_runner(runner().expect("the embedded l2-methods.json is a contract"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_contract_declares_every_export_with_its_shape() {
        let contract = contract().expect("a contract");
        assert_eq!(contract.exports().len(), 8);
        assert_eq!(
            contract.shape("api_bones__WidgetsClient__get_widget"),
            Some(Shape::Await)
        );
        assert_eq!(
            contract.shape("api_bones__NumbersClient__clamp"),
            Some(Shape::Await)
        );
        assert_eq!(
            contract.shape("api_bones__NumbersClient__list"),
            Some(Shape::List)
        );
        assert_eq!(
            contract.shape("api_bones__WidgetsClient__batch_get_widgets"),
            Some(Shape::Batch)
        );
        assert_eq!(
            contract.shape("api_bones__EventsClient__watch"),
            Some(Shape::Stream)
        );
    }

    #[test]
    fn the_dispatcher_carries_exactly_the_contract_exports() {
        let contract = contract().expect("a contract");
        let mut declared = contract.exports();
        declared.sort_unstable();
        let mut carried = crate::ffi_dispatch::EXPORTS.to_vec();
        carried.sort_unstable();
        assert_eq!(declared, carried);
    }

    #[test]
    fn a_document_that_is_not_a_contract_names_what_is_wrong() {
        let parse = contract_of("{").expect_err("not json");
        assert!(parse.contains("does not parse"), "{parse}");
        let none = contract_of("{}").expect_err("no methods");
        assert!(none.contains("no `methods`"), "{none}");
        let nameless = contract_of(r#"{"methods":[{"kind":"list"}]}"#).expect_err("no export");
        assert!(nameless.contains("has no export"), "{nameless}");
        let kind = contract_of(r#"{"methods":[{"export":"a__b","kind":"push"}]}"#)
            .expect_err("unknown kind");
        assert!(kind.contains("a__b"), "{kind}");
    }

    #[tokio::test]
    async fn a_run_passes_when_its_steps_pass_and_fails_when_they_fail_or_panic() {
        assert!(on_big_stack(|| async { true }).await);
        assert!(!on_big_stack(|| async { false }).await);
        assert!(
            !on_big_stack(|| async {
                let passed: Vec<bool> = Vec::new();
                passed[0]
            })
            .await
        );
    }

    #[tokio::test]
    async fn the_steps_run_on_a_thread_with_the_stack_they_need() {
        let name =
            on_big_stack(|| async { std::thread::current().name() == Some("sdk-lane-steps") })
                .await;
        assert!(name);
    }

    #[test]
    fn the_runner_registers_once_per_process() {
        // Another test of this process may have registered first; after one
        // registration a second one loses.
        let _ = register();
        assert!(!register());
    }
}

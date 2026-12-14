// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The runner of the Rust steps: the contract the foreign lane must carry and
//! the run a harness starts.

use std::future::Future;

use api_bones_sdk_call_contract_rust::{contract_features, surfaces_in_scope};
use api_bones_sdk_testkit::{Contract, RunConfig, RunFuture, Runner, register_runner};

/// The stack the steps run on: a deep step future (a retried call inside a
/// joined batch inside a scenario) overflows the default of a spawned thread.
const STACK: usize = 16 * 1024 * 1024;

/// The exports of the test service's Layer 2, as the emitter wrote them.
const METHODS: &str = include_str!("../../../../api-bones-test-service-sdk-ts/l2-methods.json");

/// The target whose scope selects the features this lane runs: the lane stands
/// for the foreign (Kotlin) dispatchers.
const TARGET: &str = "kotlin";

/// The contract `methods` (the content of `l2-methods.json`) declares, held to
/// the exports of `surfaces`: the surfaces whose contract the lane executes.
///
/// # Errors
/// What is wrong with the document: it does not parse, has no methods, or
/// declares an export without a name or a surface, or of a kind the lane
/// cannot carry.
pub fn contract_of<S: Into<String>>(
    methods: &str,
    surfaces: impl IntoIterator<Item = S>,
) -> Result<Contract, String> {
    Contract::from_methods(&[methods])?.executing(surfaces)
}

/// The contract of the test service's Layer 2 for the lane: the exports of the
/// surfaces of the features in the scope of `TARGET`.
///
/// # Errors
/// See [`contract_of`]; and the features of the contract that cannot be read
/// or that no surface owns.
pub fn contract() -> Result<Contract, String> {
    let directory = std::path::PathBuf::from(contract_features());
    contract_of(METHODS, surfaces_in_scope(&directory, TARGET)?)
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
        on_big_stack(move || {
            api_bones_sdk_call_contract_rust::run(TARGET.to_owned(), features, tags)
        })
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
    use api_bones_sdk_testkit::Shape;

    use super::*;

    #[test]
    fn the_embedded_contract_declares_every_export_with_its_shape() {
        let contract = contract().expect("a contract");
        assert!(contract.exports().len() >= crate::ffi_dispatch::EXPORTS.len());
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
    fn the_dispatcher_carries_every_export_the_lane_must_carry_and_only_declared_ones() {
        let contract = contract().expect("a contract");
        let carried = crate::ffi_dispatch::EXPORTS;
        let missing: Vec<_> = contract
            .required()
            .into_iter()
            .filter(|export| !carried.contains(export))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        let declared = contract.exports();
        let undeclared: Vec<_> = carried
            .iter()
            .filter(|export| !declared.contains(export))
            .collect();
        assert!(undeclared.is_empty(), "{undeclared:?}");
    }

    #[test]
    fn a_contract_is_held_to_the_exports_of_the_surfaces_the_lane_executes() {
        let methods = r#"{"methods":[
            {"export":"a__one","surface":"sdk-call","kind":"unary"},
            {"export":"a__two","surface":"sdk-browser-host","kind":"unary"}]}"#;
        let held = contract_of(methods, ["sdk-call"]).expect("a contract");
        assert_eq!(held.required(), ["a__one"]);
        assert_eq!(held.exports(), ["a__one", "a__two"]);
        let both = contract_of(methods, ["sdk-call", "sdk-browser-host"]).expect("a contract");
        assert_eq!(both.required(), ["a__one", "a__two"]);
    }

    #[test]
    fn a_lane_that_executes_no_surface_has_no_contract() {
        let methods = r#"{"methods":[{"export":"a__one","surface":"sdk-call","kind":"unary"}]}"#;
        let none: [&str; 0] = [];
        let why = contract_of(methods, none).expect_err("no surface");
        assert!(why.contains("executes no surface"), "{why}");
    }

    #[test]
    fn the_lane_executes_the_surfaces_of_its_target() {
        let directory = std::path::PathBuf::from(contract_features());
        let surfaces = surfaces_in_scope(&directory, TARGET).expect("surfaces");
        assert!(surfaces.contains("sdk-call"), "{surfaces:?}");
    }

    #[test]
    fn a_document_that_is_not_a_contract_names_what_is_wrong() {
        let none_executed: [&str; 0] = [];
        let parse = contract_of("{", none_executed).expect_err("not json");
        assert!(parse.contains("does not parse"), "{parse}");
        let none = contract_of("{}", none_executed).expect_err("no methods");
        assert!(none.contains("no `methods`"), "{none}");
        let nameless =
            contract_of(r#"{"methods":[{"kind":"list"}]}"#, none_executed).expect_err("no export");
        assert!(nameless.contains("has no export"), "{nameless}");
        let kind = contract_of(
            r#"{"methods":[{"export":"a__b","surface":"s","kind":"push"}]}"#,
            none_executed,
        )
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

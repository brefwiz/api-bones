// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The TypeScript lane: this test binary stays the parent that owns the
//! scenarios, the fixture and the census, and runs the generated dispatch
//! (`SDK_LANE_NODE_DISPATCH`) as a Node child over a socket. The scenarios run
//! as the direct lane's, through the Layer 2 clients the installed lane
//! carries to the child. `SDK_LANE=typescript` selects it; `SDK_LANE_FEATURES`
//! (the features directory) and `SDK_LANE_TAGS` narrow the run. The lane runs
//! the features whose scope names TypeScript, and carries every export of the
//! surfaces those features belong to.
//!
//! A literal step target runs the same way through [`run_surface`]: its
//! contract is its one surface, and its scenarios are its own cucumber steps,
//! calling through the test service's lane proxies.

use std::ffi::OsString;
use std::process::Command;

use api_bones_sdk_testkit::{
    Contract, LaneHarness, RunConfig, RunFuture, Runner, child, register_runner, wire,
};

use crate::corpus::surfaces_in_scope;
use crate::lane::Kind;
use crate::suite::{contract_features, features_directory, on_big_stack, run_kind};

/// The value of `SDK_LANE` that selects this lane.
const LANE: &str = "typescript";

/// The target whose scope selects the features this lane runs.
const TARGET: &str = "typescript";

/// The exports of the test service's Layer 2, as the emitter wrote them.
const METHODS: &str = include_str!("../../../../api-bones-test-service-sdk-ts/l2-methods.json");

/// The exports of the opener package, the second wrapper the dispatch drives.
const OPENER_METHODS: &str =
    include_str!("../../../../api-bones-test-service-opener-ts/l2-methods.json");

/// Whether `lane`, the value of `SDK_LANE`, selects the TypeScript lane.
pub(crate) fn selected(lane: Option<&str>) -> bool {
    lane == Some(LANE)
}

/// The Node child that runs the compiled dispatch file `dispatch`.
fn node(dispatch: Option<OsString>) -> Result<Command, String> {
    let dispatch = dispatch.filter(|file| !file.is_empty()).ok_or_else(|| {
        "SDK_LANE=typescript needs SDK_LANE_NODE_DISPATCH, the compiled LaneDispatch.js".to_owned()
    })?;
    let mut node = Command::new("node");
    node.arg(dispatch);
    Ok(node)
}

/// The contract of the lane: the exports of the surfaces of the features
/// `features` (a features directory or one feature file) holds in the scope of
/// the lane.
fn contract(features: &str) -> Result<Contract, String> {
    let surfaces = surfaces_in_scope(&features_directory(features.into()), TARGET)?;
    Contract::from_methods(&[METHODS, OPENER_METHODS])?.executing(surfaces)
}

/// The scenarios `features` and `tags` select, on a thread of their own so the
/// runtime that pumps the child is never held by a step.
fn steps(features: String, tags: String) -> RunFuture {
    let run = tokio::task::spawn_blocking(move || {
        on_big_stack(Kind::Direct, move || {
            run_kind(Kind::Direct, TARGET, features, tags)
        })
    });
    Box::pin(async move { run.await.unwrap_or(false) })
}

/// The contract of a literal step target: the exports of `surface` alone.
fn surface_contract(surface: &str) -> Result<Contract, String> {
    Contract::from_methods(&[METHODS, OPENER_METHODS])?.executing([surface])
}

/// The literal steps `steps` over the feature file `features`, on a thread of
/// their own as [`steps`] runs the corpus.
fn literal<F>(features: String, steps: fn(String) -> F) -> RunFuture
where
    F: Future<Output = bool> + 'static,
{
    let run =
        tokio::task::spawn_blocking(move || on_big_stack(Kind::Direct, move || steps(features)));
    Box::pin(async move { run.await.unwrap_or(false) })
}

/// Runs the lane against `dispatch` and returns the exit code of the run.
async fn start(dispatch: Option<OsString>, features: String, tags: String) -> i32 {
    let contract = contract(&features);
    let runner = |RunConfig { features, tags }| self::steps(features, tags);
    launch(dispatch, contract, runner, features, tags).await
}

/// Runs the lane of `contract`, whose scenarios `runner` runs, against
/// `dispatch` and returns the exit code of the run.
async fn launch(
    dispatch: Option<OsString>,
    contract: Result<Contract, String>,
    runner: impl Fn(RunConfig) -> RunFuture + Send + Sync + 'static,
    features: String,
    tags: String,
) -> i32 {
    let node = match node(dispatch) {
        Ok(node) => node,
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    let contract = match contract {
        Ok(contract) => contract,
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    let _ = register_runner(Runner::new(contract, runner));
    match LaneHarness::new(wire::encode_config(&features, &tags)) {
        Ok(harness) => child::run(&harness, node).await,
        Err(error) => {
            eprintln!("the lane harness does not start: {error}");
            2
        }
    }
}

/// Runs the lane the environment describes and returns the exit code of the
/// run.
pub(crate) async fn run() -> i32 {
    let features = std::env::var("SDK_LANE_FEATURES").unwrap_or_else(|_| contract_features());
    let tags = std::env::var("SDK_LANE_TAGS").unwrap_or_default();
    start(std::env::var_os("SDK_LANE_NODE_DISPATCH"), features, tags).await
}

/// Runs the literal steps `steps` of the feature file `features` through the
/// lane held to `surface` alone, and returns the exit code of the run. Every
/// scenario of the file runs: no tag expression narrows it.
pub(crate) async fn run_surface<F>(surface: &str, features: String, steps: fn(String) -> F) -> i32
where
    F: Future<Output = bool> + 'static,
{
    let runner = move |RunConfig { features, .. }| literal(features, steps);
    launch(
        std::env::var_os("SDK_LANE_NODE_DISPATCH"),
        surface_contract(surface),
        runner,
        features,
        String::new(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_typescript_selects_the_lane() {
        assert!(selected(Some("typescript")));
        assert!(!selected(Some("ffi")));
        assert!(!selected(Some("")));
        assert!(!selected(None));
    }

    #[test]
    fn the_child_is_node_running_the_dispatch_file() {
        let command = node(Some("dist/LaneDispatch.js".into())).expect("a command");
        assert_eq!(command.get_program(), "node");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["dist/LaneDispatch.js"]);
    }

    #[test]
    fn no_dispatch_file_is_no_lane() {
        let why = node(None).expect_err("no file");
        assert!(why.contains("SDK_LANE_NODE_DISPATCH"), "{why}");
        let why = node(Some(OsString::new())).expect_err("an empty file name");
        assert!(why.contains("SDK_LANE_NODE_DISPATCH"), "{why}");
    }

    #[test]
    fn the_contract_of_the_lane_requires_the_exports_of_its_surfaces() {
        let declared = Contract::from_methods(&[METHODS, OPENER_METHODS]).expect("a contract");
        let held = contract(&contract_features()).expect("a contract");
        assert_eq!(held.exports(), declared.exports());
        let required = held.required();
        assert!(
            required.contains(&"api_bones__NumbersClient__list"),
            "the sdk-call surface is not required: {required:?}"
        );
        assert!(
            required
                .iter()
                .all(|export| declared.shape(export).is_some())
        );
        let named = contract(&format!("{}/sdk_call.feature", contract_features()));
        assert_eq!(named.expect("a contract"), held);
    }

    #[test]
    fn the_contract_of_a_surface_requires_and_owes_what_it_alone_exercises() {
        let held = surface_contract("sdk-host-interface").expect("a contract");
        assert_eq!(
            held.required(),
            [
                "api_bones__LabelWatch__read",
                "api_bones__LabelWatch__read_card",
                "api_bones__LabelWatch__read_within",
                "api_bones__WidgetsClient__claim_widget",
                "api_bones__WidgetsClient__unclaim_widget",
                "api_bones__WidgetsClient__watch_labels",
            ]
        );
        assert_eq!(
            held.owed_idioms(),
            api_bones_sdk_testkit::census::HOST_INTERFACE_IDIOMS
        );
    }

    #[test]
    fn the_contract_of_the_client_constructor_surface_owes_await_alone() {
        let held = surface_contract("sdk-client-constructor").expect("a contract");
        assert_eq!(
            held.required(),
            [
                "api_bones__DeskClient__over_lobby",
                "api_bones__DeskClient__session_in_hand",
                "api_bones__LobbyClient__enter",
            ]
        );
        assert_eq!(
            held.owed_idioms(),
            api_bones_sdk_testkit::census::CLIENT_CONSTRUCTOR_IDIOMS
        );
    }

    #[test]
    fn the_contract_of_the_object_surface_owes_await_and_stream() {
        let held = surface_contract("sdk-object").expect("a contract");
        assert_eq!(held.required().len(), 10);
        assert_eq!(
            held.owed_idioms(),
            api_bones_sdk_testkit::census::SDK_OBJECT_IDIOMS
        );
    }

    #[tokio::test]
    async fn the_literal_steps_give_the_verdict_of_the_run() {
        async fn named(features: String) -> bool {
            features == "yes"
        }
        assert!(literal("yes".to_owned(), named).await);
        assert!(!literal("no".to_owned(), named).await);
    }

    #[test]
    fn features_that_cannot_be_read_are_no_contract() {
        let why = contract("/no/such/features").expect_err("no directory");
        assert!(why.contains("/no/such/features"), "{why}");
    }

    #[tokio::test]
    async fn a_run_without_a_dispatch_file_ends_red_before_anything_starts() {
        assert_eq!(start(None, contract_features(), String::new()).await, 2);
    }

    #[tokio::test]
    async fn features_that_cannot_be_read_end_the_run_red_before_anything_starts() {
        let features = "/no/such/features".to_owned();
        let code = start(Some("LaneDispatch.js".into()), features, String::new()).await;
        assert_eq!(code, 2);
    }

    #[tokio::test]
    async fn steps_that_cannot_run_are_a_failed_run() {
        assert!(!steps(contract_features(), "@a and (".to_owned()).await);
    }
}

// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The shared harness of the interpreter tests: a run of one scenario program
//! through either backend against the one `sdk-call` fixture, served in this
//! process by the testkit.

use std::sync::Arc;
use std::time::Duration;

use api_bones_sdk_testkit::golden::Golden;
use api_bones_sdk_testkit::interp::direct::DirectBackend;
use api_bones_sdk_testkit::interp::ffi::FfiBackend;
use api_bones_sdk_testkit::interp::served::{Scenario, Server};
use api_bones_sdk_testkit::interp::{Failure, Interp};
use api_bones_sdk_testkit::program::ScenarioProgram;
use serde_json::Value;
use tokio::sync::Mutex;

/// The stack a run needs: a retried call inside a joined batch inside a
/// scenario nests deeper than the default of a spawned thread allows.
const STACK: usize = 16 * 1024 * 1024;

/// The longest a scenario may run.
const LIMIT: Duration = Duration::from_secs(120);

/// The ffi revision cache is the process's: one ffi run at a time.
static FFI_ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

/// The backend a program runs through.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// The idiomatic Layer 2.
    Direct,
    /// The uniffi scaffolding.
    Ffi,
}

/// What a run came to: the interpreter's verdict and the fixture's close.
pub struct Ran {
    /// The golden the interpreter recorded, or the step that failed.
    pub run: Result<Golden, Failure>,
    /// The close of the scenario: red when the server saw an unscripted request.
    pub closed: Result<(), String>,
}

fn failure(text: &str) -> Failure {
    Failure {
        step: String::new(),
        text: text.to_owned(),
    }
}

/// Runs `scenario` through `kind` against a fresh namespace of a fresh
/// fixture, and closes the namespace.
pub async fn run(kind: Kind, scenario: &ScenarioProgram) -> Ran {
    let opened = match Server::start().await {
        Ok(server) => server.begin(&scenario.slug, "00").await,
        Err(error) => Err(error),
    };
    let opened = match opened {
        Ok(opened) => opened,
        Err(error) => {
            return Ran {
                run: Err(failure(&error)),
                closed: Err(error),
            };
        }
    };
    let fixture = opened.scenario.clone();
    let run = match kind {
        Kind::Direct => {
            let backend = DirectBackend::new(opened.base_url, opened.alt_base_url);
            drive(backend, fixture, scenario).await
        }
        Kind::Ffi => {
            let _held = FFI_ONE_AT_A_TIME.lock().await;
            let backend = FfiBackend::new(&opened.base_url, &opened.alt_base_url);
            drive(backend, fixture, scenario).await
        }
    };
    let closed = opened.scenario.end().await;
    Ran { run, closed }
}

async fn drive<B: api_bones_sdk_testkit::interp::Backend>(
    backend: B,
    fixture: Scenario,
    scenario: &ScenarioProgram,
) -> Result<Golden, Failure> {
    let mut interp = Interp::new(Arc::new(backend), fixture);
    let run = interp.run(scenario, "sdk_call", "00", "00");
    tokio::time::timeout(LIMIT, run)
        .await
        .unwrap_or_else(|_| Err(failure("the scenario ran past its limit")))
}

/// Builds a scenario program from its JSON.
///
/// # Panics
/// When `value` is not a scenario program.
#[must_use]
pub fn program(value: Value) -> ScenarioProgram {
    serde_json::from_value(value).expect("the value is a scenario program")
}

/// Runs the future `make` builds on a thread of its own with the stack the
/// steps need and a multi-threaded runtime.
///
/// # Panics
/// When the thread or the runtime does not start, or the future panics.
pub fn on_big_stack<F>(make: impl FnOnce() -> F + Send + 'static)
where
    F: Future<Output = ()>,
{
    std::thread::Builder::new()
        .name("interp".to_owned())
        .stack_size(STACK)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(STACK)
                .build()
                .expect("the runtime starts")
                .block_on(make());
        })
        .expect("the thread spawns")
        .join()
        .expect("the run did not panic");
}

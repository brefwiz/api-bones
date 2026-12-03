// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The suite of the contract: every scenario of the corpus, run whole.
//!
//! The corpus compiled every step of the features through the testkit's table
//! into a program, and the interpreter runs that program through the lane's
//! backend; a failure is reported at the step that caused it. A feature that
//! does not parse and a step the corpus does not compile fail before anything
//! runs. No feature file holds a canary: a run of the whole corpus runs them
//! after the features, so their ops reach its evidence.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use api_bones_sdk_testkit::canary::{self, Form};
use gherkin::tagexpr::TagOperation;

use crate::corpus::Corpus;
use crate::lane::{Kind, Lane};

/// Who may use the process's one ffi revision cache: any number of tests
/// walking ffi lists as identities of their own, or one ffi lane that empties
/// it at every scenario, never both. A shared hold never waits on a writer
/// that is only waiting, so a test may hold it more than once.
struct CacheGate {
    state: Mutex<GateState>,
    changed: Condvar,
}

struct GateState {
    readers: usize,
    writer: bool,
    /// Askers blocked in `wait_until`, so a test can see one is blocked.
    waiting: usize,
}

static GATE: CacheGate = CacheGate::new();

impl CacheGate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                readers: 0,
                writer: false,
                waiting: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn hold_shared(&self) {
        self.wait_until(|state| !state.writer, |state| state.readers += 1);
    }

    fn hold_exclusive(&self) {
        self.wait_until(
            |state| !state.writer && state.readers == 0,
            |state| state.writer = true,
        );
    }

    fn release_shared(&self) {
        self.release(|state| state.readers -= 1);
    }

    fn release_exclusive(&self) {
        self.release(|state| state.writer = false);
    }

    fn wait_until(&self, free: impl Fn(&GateState) -> bool, take: impl FnOnce(&mut GateState)) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while !free(&state) {
            state.waiting += 1;
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.waiting -= 1;
        }
        take(&mut state);
    }

    fn release(&self, give: impl FnOnce(&mut GateState)) {
        give(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }

    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting
    }
}

/// A shared hold on the process's ffi revision cache, released on drop.
#[must_use]
pub struct SharedCache(());

/// The one exclusive hold on the process's ffi revision cache, released on drop.
#[must_use]
pub struct ExclusiveCache(());

/// Holds the cache shared: waits while an ffi lane holds it exclusively.
pub fn shared_cache() -> SharedCache {
    GATE.hold_shared();
    SharedCache(())
}

/// Holds the cache exclusively: waits until no test holds it.
pub fn exclusive_cache() -> ExclusiveCache {
    GATE.hold_exclusive();
    ExclusiveCache(())
}

impl Drop for SharedCache {
    fn drop(&mut self) {
        GATE.release_shared();
    }
}

impl Drop for ExclusiveCache {
    fn drop(&mut self) {
        GATE.release_exclusive();
    }
}

/// The stack a lane runs on: a retried call inside a joined batch inside a
/// scenario nests deeper than the default of a spawned thread allows.
const STACK: usize = 16 * 1024 * 1024;

/// Runs the canaries, whose wrong expectations prove that the assertions of
/// the lane can go red, and says whether every one did so by assertion.
async fn run_canaries(lane: &Lane) -> bool {
    let mut passed = true;
    for entry in lane.canaries() {
        if let Some(why) = lane.execute(entry).await.refusal() {
            eprintln!(
                "the canary `{}` did not go red by assertion: {why}",
                entry.program.title
            );
            passed = false;
        }
    }
    passed
}

/// Whether `expression` selects a scenario that carries `tags`, its own and
/// those of its feature and rule, each without its `@`.
fn selects(expression: &TagOperation, tags: &[String]) -> bool {
    match expression {
        TagOperation::And(left, right) => selects(left, tags) && selects(right, tags),
        TagOperation::Or(left, right) => selects(left, tags) || selects(right, tags),
        TagOperation::Not(inner) => !selects(inner, tags),
        TagOperation::Tag(wanted) => tags.contains(wanted),
    }
}

/// Runs the scenarios of the features that `base` selects, and says whether
/// every one held.
async fn run_features(lane: &Lane, base: Option<&TagOperation>) -> bool {
    let mut passed = true;
    let selected = lane.entries().filter(|entry| {
        !entry.canary && base.is_none_or(|expression| selects(expression, &entry.tags))
    });
    for entry in selected {
        let verdict = lane.execute(entry).await;
        if let Some((at, why)) = &verdict.stopped {
            eprintln!(
                "`{}` of {} (line {}) stopped at `{}`: {why}",
                entry.program.title,
                entry.feature,
                entry.program.line,
                entry.authored.get(*at).map_or("", String::as_str)
            );
        }
        passed &= verdict.refusal().is_none();
    }
    passed
}

/// The features of the contract this lane drives. A feature whose scope does
/// not hold the lane's language is not run by it: scope comes from `SPEC.md`
/// and the members files.
#[must_use]
pub fn contract_features() -> String {
    format!("{}/../features", env!("CARGO_MANIFEST_DIR"))
}

/// The goldens the direct lane records and every lane verifies.
fn golden_directory() -> PathBuf {
    PathBuf::from(format!("{}/../golden", env!("CARGO_MANIFEST_DIR")))
}

/// The directory a run reads: `path` itself, or the directory of the feature
/// file it names.
pub(crate) fn features_directory(path: PathBuf) -> PathBuf {
    let directory = path.parent().filter(|_| path.is_file());
    directory.map_or_else(|| path.clone(), Path::to_path_buf)
}

/// Runs the scenarios of the contract that `tags` selects, one at a time,
/// through `kind`, and says whether every one passed. `features` is the
/// contract's feature file or the directory that holds it. A feature outside
/// the scope of `target` is not loaded; an empty `tags` selects every other
/// scenario, and then every canary.
pub async fn run_kind(kind: Kind, target: &str, features: String, tags: String) -> bool {
    let features = features_directory(features.into());
    let narrowed = !tags.trim().is_empty();
    let base = if narrowed {
        match tags.parse::<TagOperation>() {
            Ok(expression) => Some(expression),
            Err(error) => {
                eprintln!("the tag expression `{tags}` does not parse: {error:?}");
                return false;
            }
        }
    } else {
        None
    };
    let lane = match Lane::start(kind, target, &features, golden_directory()).await {
        Ok(lane) => lane,
        Err(error) => {
            eprintln!("the {} lane cannot start: {error}", kind.name());
            return false;
        }
    };
    let mut passed = run_features(&lane, base.as_ref()).await;
    let closed = if narrowed {
        lane.finish_filtered()
    } else {
        passed &= run_canaries(&lane).await;
        lane.finish()
    };
    if let Err(red) = closed {
        eprintln!("the evidence of the {} lane is red: {red}", kind.name());
        passed = false;
    }
    passed
}

/// Runs the future `make` builds on a thread of its own with the stack the
/// steps need and a multi-threaded runtime, so the caller's runtime never
/// hosts a step, and says whether it passed.
pub(crate) fn on_big_stack<F>(kind: Kind, make: impl FnOnce() -> F + Send + 'static) -> bool
where
    F: Future<Output = bool>,
{
    let run = std::thread::Builder::new()
        .name(format!("sdk-call-{}", kind.name()))
        .stack_size(STACK)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(STACK)
                .build()
                .map_err(|error| eprintln!("the runtime does not start: {error}"))
                .ok()?;
            Some(runtime.block_on(make()))
        });
    match run.map(std::thread::JoinHandle::join) {
        Ok(Ok(Some(passed))) => passed,
        Ok(Ok(None)) => false,
        Ok(Err(_)) => {
            eprintln!("the {} lane panicked", kind.name());
            false
        }
        Err(error) => {
            eprintln!("the {} lane does not spawn: {error}", kind.name());
            false
        }
    }
}

/// The contract's corpus, compiled once for every canary of the process.
fn canary_corpus() -> Result<Arc<Corpus>, String> {
    static CORPUS: OnceLock<Result<Arc<Corpus>, String>> = OnceLock::new();
    CORPUS
        .get_or_init(|| Corpus::load(&PathBuf::from(contract_features()), "rust").map(Arc::new))
        .clone()
}

/// Runs the canary of `form` alone through `kind`, against the committed
/// goldens, and says whether its wrong expectation went red by assertion.
#[must_use]
pub fn canary_goes_red(kind: Kind, form: Form) -> bool {
    // The ffi lane's revision cache is the process's: an ffi canary runs alone,
    // while no other test walks an ffi list. A direct canary holds nothing.
    let _cache = matches!(kind, Kind::Ffi).then(exclusive_cache);
    on_big_stack(kind, move || async move {
        let started = match canary_corpus() {
            Ok(corpus) => Lane::over(kind, corpus, golden_directory()).await,
            Err(error) => Err(error),
        };
        let lane = match started {
            Ok(lane) => lane,
            Err(error) => {
                eprintln!("the {} lane cannot start: {error}", kind.name());
                return false;
            }
        };
        let title = canary::row(form).title;
        let Some(entry) = lane.canaries().find(|entry| entry.program.title == title) else {
            eprintln!("the corpus holds no canary `{title}`");
            return false;
        };
        let verdict = lane.execute(entry).await;
        let refusal = verdict.refusal();
        if let Some(why) = refusal {
            eprintln!("the canary `{title}` did not go red by assertion: {why}");
        }
        refusal.is_none()
    })
}

/// Runs the contract through `kind` and exits the process with the verdict.
pub fn exit_with(kind: Kind) -> ! {
    let passed = on_big_stack(kind, move || {
        run_kind(kind, "rust", contract_features(), String::new())
    });
    std::process::exit(i32::from(!passed));
}

/// Runs the scenarios `tags` selects, of the features the lane of `target`
/// carries, through the direct lane, on a thread of its own, and says whether
/// every one passed. It reads no verdict from the harness and never exits the
/// process.
pub async fn run(target: String, features: String, tags: String) -> bool {
    on_big_stack(Kind::Direct, move || async move {
        run_kind(Kind::Direct, &target, features, tags).await
    })
}

#[cfg(test)]
mod tests {
    use api_bones_sdk_testkit::golden::path as golden_path;

    use super::*;

    #[test]
    fn a_feature_file_names_the_directory_that_holds_it() {
        let directory = PathBuf::from(contract_features());
        let file = directory.join("sdk_call.feature");
        assert_eq!(features_directory(file), directory);
        assert_eq!(features_directory(directory.clone()), directory);
    }

    #[test]
    fn the_goldens_sit_beside_the_features_of_the_contract() {
        assert!(golden_directory().ends_with("golden"));
        assert!(PathBuf::from(contract_features()).ends_with("features"));
    }

    #[tokio::test]
    async fn an_unparsable_tag_expression_fails_the_run() {
        let run = run_kind(Kind::Direct, "rust", contract_features(), "@a and (".into());
        assert!(!run.await);
    }

    #[test]
    fn a_stopped_scenario_fails_the_features_and_the_later_ones_still_run() {
        assert!(on_big_stack(Kind::Direct, || async {
            // The whole contract, which the validator asks for, with one
            // wrong answer in the first of the two scenarios picked.
            let features = crate::scratch("stopped-features");
            let goldens = crate::scratch("stopped-goldens");
            let contract =
                std::fs::read_to_string(Path::new(&contract_features()).join("sdk_call.feature"))
                    .unwrap();
            let right = "between 1 and 10 through the SDK\n    Then the static answer is 10\n";
            let wrong = "between 1 and 10 through the SDK\n    Then the static answer is 11\n";
            assert_eq!(contract.matches(right).count(), 1);
            let picked = "  Scenario: A static function holds a value";
            assert_eq!(contract.matches(picked).count(), 2);
            let changed = contract
                .replace(right, wrong)
                .replace(picked, &format!("  @picked\n{picked}"));
            std::fs::write(features.join("sdk_call.feature"), changed).unwrap();

            let mut lane = Lane::start(Kind::Direct, "rust", &features, goldens.clone())
                .await
                .ok()
                .and_then(std::sync::Arc::into_inner)
                .unwrap();
            lane.record_goldens();
            let base: TagOperation = "@picked".parse().unwrap();
            assert!(!run_features(&lane, Some(&base)).await);

            let golden = |slug: &str| golden_path(&goldens, "sdk_call", slug).is_file();
            assert!(!golden(
                "a_static_function_holds_a_value_above_its_bounds_at_the_upper_one"
            ));
            assert!(golden(
                "a_static_function_holds_a_value_below_its_bounds_at_the_lower_one"
            ));
            std::fs::remove_dir_all(features).unwrap();
            std::fs::remove_dir_all(goldens).unwrap();
            true
        }));
    }

    #[test]
    fn a_tag_expression_selects_by_the_tags_of_a_scenario() {
        let tags = ["a".to_owned(), "b".to_owned()];
        let held = |text: &str| selects(&text.parse().unwrap(), &tags);
        assert!(held("@a and @b"));
        assert!(held("@c or @b"));
        assert!(held("not @c"));
        assert!(!held("@a and not @b"));
        assert!(!held("@c"));
    }

    #[tokio::test]
    async fn a_tag_expression_that_selects_nothing_fails_the_run() {
        let run = run_kind(
            Kind::Direct,
            "rust",
            contract_features(),
            "@no-such-tag".into(),
        );
        assert!(!run.await);
    }

    /// The order in which a holder and an asker ran their critical sections on
    /// a gate of their own: the holder takes `hold`, the asker thread asks for
    /// `ask`, and the holder logs and releases only once the asker is seen
    /// blocked on the gate (or has got through it, which a gate that excludes
    /// never allows).
    fn held_then_asked(
        hold: fn(&CacheGate),
        release: fn(&CacheGate),
        ask: fn(&CacheGate),
        names: [&'static str; 2],
    ) -> Vec<&'static str> {
        let gate = CacheGate::new();
        let log = Mutex::new(Vec::new());
        hold(&gate);
        std::thread::scope(|scope| {
            let asking = scope.spawn(|| {
                ask(&gate);
                log.lock().unwrap().push(names[1]);
            });
            while gate.waiting() == 0 && !asking.is_finished() {
                std::thread::yield_now();
            }
            log.lock().unwrap().push(names[0]);
            release(&gate);
        });
        log.into_inner().unwrap()
    }

    #[test]
    fn shared_holds_nest() {
        let a = shared_cache();
        let b = shared_cache();
        drop((a, b));
        let _writer = exclusive_cache();
    }

    #[test]
    fn an_exclusive_hold_waits_for_every_shared_one() {
        let log = held_then_asked(
            CacheGate::hold_shared,
            CacheGate::release_shared,
            CacheGate::hold_exclusive,
            ["reader", "writer"],
        );
        assert_eq!(log, ["reader", "writer"]);
    }

    #[test]
    fn a_shared_hold_waits_for_the_exclusive_one() {
        let log = held_then_asked(
            CacheGate::hold_exclusive,
            CacheGate::release_exclusive,
            CacheGate::hold_shared,
            ["writer", "reader"],
        );
        assert_eq!(log, ["writer", "reader"]);
    }
}

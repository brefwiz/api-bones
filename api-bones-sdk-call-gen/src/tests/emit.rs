// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The traversal every emitter shares: which method of [`Syntax`] renders each
//! op, and what an emitter reads out of a [`Planned`] op. Every character of
//! generated code comes from the [`Syntax`] implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context as _, anyhow, bail};
use api_bones_sdk_model::Model;
use api_bones_sdk_testkit::program::{
    Base, By, Cached, Client, ListItem, Op, OpKind, SourceMode, SpanIs, SyncFn,
};
use serde_json::{Value, json};

use super::members::has_refused_outcome;
use super::suite::{Emitter, Feature, Generated, Planned, Scenario, Step, Suite, pascal};
use api_bones_sdk_gen::wrapper_common::{Bound, ordered_args, ordered_names};

/// The op being rendered, the reference its evidence names it by, and the name
/// of the value its id gives.
#[derive(Clone, Copy)]
pub(super) struct At<'a> {
    pub p: &'a Planned,
    pub reference: &'a str,
    pub name: &'a str,
}

/// A call as an op names it.
#[derive(Clone, Copy)]
pub(super) struct Invocation<'a> {
    pub sdk: &'a str,
    pub client: Client,
    pub method: &'a str,
    pub args: &'a Value,
    pub trace: Option<&'a str>,
}

/// How a list pages, besides the arguments of its call.
#[derive(Clone, Copy)]
pub(super) struct Paging {
    pub size: Option<u32>,
    pub prefetch: Option<u8>,
}

/// A walk of the list `of`.
#[derive(Clone, Copy)]
pub(super) struct Walking<'a> {
    pub of: &'a str,
    pub by_pages: bool,
    pub leave_after: Option<u32>,
}

/// A cache expectation as the direct lane runs it: as the caller who asks, a
/// fresh SDK opened like the last one walks the same list by pages after the
/// fixture marks its revisions; every page is from the cache or none is, then
/// the fixture judges whether the requests carried the revision.
pub(super) struct Probe<'a> {
    /// The open op the fresh SDK is opened like.
    pub opened: &'a Planned,
    pub base: Base,
    pub default_page_size: Option<u32>,
    /// The list call; its `sdk` names the fresh SDK.
    pub run: Invocation<'a>,
    /// Whether every page is from the cache.
    pub holds: bool,
    /// The host call that signs in the caller who asks, when one is named.
    pub ask: Option<String>,
    /// The host call that signs the current caller in again after the walk.
    pub back: Option<String>,
    /// The literal of the fixture op sent before the list opens.
    pub mark: String,
    /// The literal of the fixture op that judges the revision after the walk.
    pub revision: String,
}

/// What the ops before the one being rendered left behind, as the direct
/// lane's interpreter keeps it.
#[derive(Default)]
struct Context<'a> {
    /// The last open the fixture did not refuse, with its address and page size.
    opened: Option<(&'a Planned, Base, Option<u32>)>,
    /// The caller the last host sign-in with the default bearer named.
    caller: Option<(&'a str, &'a str)>,
}

impl<'a> Context<'a> {
    fn note(&mut self, p: &'a Planned) {
        match &p.op {
            Op::Open {
                base,
                default_page_size,
                ..
            } if !p.golden_has_refusal() => self.opened = Some((p, *base, *default_page_size)),
            Op::HostCaller {
                subject,
                org,
                bearer: None,
            } => self.caller = Some((subject.as_str(), org.as_str())),
            _ => {}
        }
    }
}

/// What surrounds the statements of one scenario's test.
pub(super) struct Frame {
    /// The statement every body starts with.
    pub first: &'static str,
    pub head: String,
    pub indent: &'static str,
    pub foot: &'static str,
}

/// One op as the statements of a test, or the reason it cannot be rendered.
pub(super) enum Rendered {
    Lines(Vec<String>),
    Unsupported(String),
}

/// An expectation as the statement the kit runs.
pub(super) enum Judged {
    Call(String),
}

/// What stops an op from rendering: the line that says so, or a failure.
pub(super) enum Stop {
    Unsupported(String),
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// The rendering of `lines`, or of what stopped them.
fn rendered(lines: Result<Vec<String>, Stop>) -> anyhow::Result<Rendered> {
    match lines {
        Ok(lines) => Ok(Rendered::Lines(lines)),
        Err(Stop::Unsupported(why)) => Ok(Rendered::Unsupported(why)),
        Err(Stop::Failed(error)) => Err(error),
    }
}

/// The list or the batch the read `op` reads; `None` for any other op.
fn read_of(op: &Op) -> Option<&str> {
    match op {
        Op::ListNext { of, .. } | Op::ListFirstPage { of, .. } | Op::BatchRead { of, .. } => {
            Some(of.as_str())
        }
        _ => None,
    }
}

/// The stop of an op that is no read of a list or a batch.
fn no_read() -> Stop {
    Stop::Unsupported("only a call or a read of a list or a batch can be spawned".into())
}

/// How one target language writes what the shared traversal asks for.
pub(super) trait Syntax {
    /// The target as the members file keys it.
    const TARGET: &'static str;
    /// The language as an error names it.
    const LANGUAGE: &'static str;
    /// The expression of the host kit.
    const HOST: &'static str;

    /// The exports of the Layer 2 crate the calls name.
    fn l2_model(&self) -> &Model;
    /// The files every suite ships besides its features' tests.
    fn support_files(&self, globals: &Globals) -> anyhow::Result<Vec<(&'static str, String)>>;
    /// The file of the tests of the feature `name`.
    fn test_path(name: &str) -> String;
    /// What surrounds the body of `scenario`'s test.
    fn frame(scenario: &Scenario) -> Frame;
    /// The file of `feature`, around the `tests` of its scenarios.
    fn feature_file(&self, suite: &Suite, feature: &Feature, tests: &str)
    -> anyhow::Result<String>;

    /// A string literal of `text`.
    fn string(text: &str) -> String;
    /// A literal of the wide integer `number`.
    fn long(number: u64) -> String;
    /// The reference to an op, from its named fields.
    fn reference(fields: &[(&str, String)]) -> String;
    /// The statement that ends a scenario at an op it cannot render.
    fn unsupported(reference: &str, why: &str) -> String;
    /// The expression of an op the host kit answers.
    fn host_call(op: &Op) -> Option<String>;
    /// The statement that runs the host call `call` as an op.
    fn host_statement(reference: &str, call: &str) -> String;
    /// The statement that sends the fixture op `literal`.
    fn fixture_statement(reference: &str, literal: &str) -> String;
    /// The statement that runs `inner` through the kit's `runner`.
    fn run_statement(runner: &str, reference: &str, inner: &str) -> String;
    /// The function that sends the fixture op `literal` and gives its answer.
    fn fixture_query(literal: &str) -> String;

    /// A string literal of the JSON text of `value`.
    fn json_string(value: &Value) -> String {
        Self::string(&value.to_string())
    }
    /// The roots `expect.surface` looks the member up on, as one expression.
    fn surface_roots(p: &Planned) -> anyhow::Result<String>;
    /// The literal of `p`'s golden outcome, or `null`: an op the direct lane
    /// did not record has no outcome to compare, only a shape to render.
    fn golden_text(p: &Planned) -> String {
        p.golden
            .as_ref()
            .filter(|_| p.recorded)
            .map_or_else(|| "null".to_owned(), Self::json_string)
    }
    /// A scenario the target cannot generate a suite that passes for.
    ///
    /// # Errors
    /// When the scenario holds ops the target would run against each other's
    /// state.
    fn check_scenario(_scenario: &Scenario) -> anyhow::Result<()> {
        Ok(())
    }

    /// `name` bound to the op that opens a handle, whose open is `expr`.
    fn opening(p: &Planned, reference: &str, name: &str, expr: &str) -> Vec<String>;
    /// Prepares the open `lines` at the other address, in a scenario that
    /// counts the connections that address accepted.
    fn before_counted_open(_lines: &mut Vec<String>) {}
    /// The SDK the open `p` opens at `base`, with `default_page_size`.
    fn open_expr(p: &Planned, base: Base, default_page_size: Option<u32>)
    -> anyhow::Result<String>;
    fn open(
        &self,
        at: At<'_>,
        base: Base,
        default_page_size: Option<u32>,
    ) -> anyhow::Result<Rendered> {
        let At { p, reference, name } = at;
        let expr = Self::open_expr(p, base, default_page_size)?;
        Ok(Rendered::Lines(Self::opening(p, reference, name, &expr)))
    }
    /// The open of one client of the SDK at `base`, without the others.
    fn open_client(&self, at: At<'_>, _base: Base, _client: Client) -> anyhow::Result<Rendered> {
        bail!(
            "the {} emitter does not render `{}`",
            Self::LANGUAGE,
            at.p.name
        )
    }
    /// The export that needs the host's durable store, called on the widgets
    /// client of `sdk` with the widget `widget`.
    fn remember(&self, at: At<'_>, _sdk: &str, _widget: &str) -> anyhow::Result<Rendered> {
        bail!(
            "the {} emitter does not render `{}`",
            Self::LANGUAGE,
            at.p.name
        )
    }
    /// The refusal `of` rendered for a person in `locale`, in the time zone
    /// `time_zone` when one is named.
    fn catalog_render(
        &self,
        at: At<'_>,
        of: &str,
        locale: &str,
        time_zone: Option<&str>,
    ) -> anyhow::Result<Rendered>;
    /// The step that makes `locale` renderable.
    fn catalog_load(&self, at: At<'_>, locale: &str) -> anyhow::Result<Rendered>;
    /// The read of the catalog chunk imports the op `id` records, or the reason
    /// the target has no such read.
    fn catalog_chunks(&self, at: At<'_>, id: &str) -> anyhow::Result<Rendered>;
    fn list_open(
        &self,
        at: At<'_>,
        run: Invocation<'_>,
        paging: Paging,
    ) -> anyhow::Result<Rendered>;
    /// What opens the batch read of `ids`, the array of the ids asked for.
    fn batch_open_expr(p: &Planned, sdk: &str, ids: &Value) -> anyhow::Result<String>;
    /// What opens the stream of `ticks` ticks.
    fn watch_open_expr(p: &Planned, sdk: &str, ticks: u32) -> anyhow::Result<String>;
    fn batch_open(&self, at: At<'_>, sdk: &str, ids: &Value) -> anyhow::Result<Rendered> {
        let At { p, reference, name } = at;
        let expr = Self::batch_open_expr(p, sdk, ids)?;
        Ok(Rendered::Lines(Self::opening(p, reference, name, &expr)))
    }
    fn watch_open(&self, at: At<'_>, sdk: &str, ticks: u32) -> anyhow::Result<Rendered> {
        let At { p, reference, name } = at;
        let expr = Self::watch_open_expr(p, sdk, ticks)?;
        Ok(Rendered::Lines(Self::opening(p, reference, name, &expr)))
    }
    fn call(&self, at: At<'_>, run: Invocation<'_>) -> anyhow::Result<Rendered>;
    /// `n` concurrent copies of `run`.
    fn call_concurrent(&self, at: At<'_>, run: Invocation<'_>, n: u32) -> anyhow::Result<Rendered> {
        self.call_each(at, &vec![run; n as usize])
    }
    /// One concurrent call per entry of `runs`, answered in the order of the entries.
    fn call_each(&self, at: At<'_>, runs: &[Invocation<'_>]) -> anyhow::Result<Rendered>;
    fn call_until_refused(
        &self,
        at: At<'_>,
        run: Invocation<'_>,
        max: u32,
    ) -> anyhow::Result<Rendered>;
    fn sync(&self, at: At<'_>, function: SyncFn, args: &Value) -> anyhow::Result<Rendered>;
    fn list_with_prefetch(&self, at: At<'_>, of: &str, pages: u8) -> anyhow::Result<Rendered>;
    fn list_resume_at(&self, at: At<'_>, of: &str, cursor: &str) -> anyhow::Result<Rendered>;
    fn list_cancel(&self, at: At<'_>, of: &str) -> anyhow::Result<Rendered>;
    fn watch_next(&self, at: At<'_>, of: &str) -> anyhow::Result<Rendered>;
    fn watch_collect(
        &self,
        at: At<'_>,
        of: &str,
        leave_after: Option<u32>,
    ) -> anyhow::Result<Rendered>;
    fn release(&self, at: At<'_>, gc: bool) -> anyhow::Result<Rendered>;
    fn wait(&self, at: At<'_>, ms: u64) -> anyhow::Result<Rendered>;
    /// The cache expectation `probe`, run through the kit's `runner`.
    fn cache(&self, at: At<'_>, runner: &str, probe: Probe<'_>) -> anyhow::Result<Rendered>;

    /// The name the projections of a read are written over.
    const VALUE: &'static str;

    /// `expr`, whose outcome the kit's `taken` catches.
    fn taken(expr: &str) -> String;
    /// The statements of an op that reads: `taken` is what it takes, `shape`
    /// the projection of what it gave and `of` the list or batch it reads.
    fn reading(
        p: &Planned,
        reference: &str,
        name: &str,
        taken: &str,
        shape: &str,
        of: Option<&str>,
    ) -> Vec<String>;
    /// What the next-page read of the list `of` takes.
    fn next_expr(p: &Planned, of: &str) -> Result<String, Stop>;
    /// What the read of the batch `of` takes.
    fn batch_expr(of: &str) -> String;
    /// The projection of `v`, what a next-page read gave: a page or the end.
    fn next_shape(p: &Planned, v: &str) -> anyhow::Result<String>;
    /// The projection of `v`, the items a batch read gave.
    fn batch_shape(p: &Planned, v: &str) -> Result<String, Stop>;
    /// The projection of `v`, the successful outcome the golden of `p` names.
    fn golden_shape(p: &Planned, v: &str) -> Result<String, Stop>;
    /// What takes the outcome of the spawn `of`.
    fn pending(p: &Planned, of: &str) -> Result<String, Stop>;
    /// What takes the call `run` when it is spawned.
    fn call_taken(&self, p: &Planned, run: Invocation<'_>) -> Result<String, Stop>;
    /// The statements that start `taken` without waiting.
    fn spawned(at: At<'_>, taken: &str) -> Result<Vec<String>, Stop>;
    /// The statement that abandons the spawned call `of`.
    fn abort_statement(reference: &str, of: &str) -> String;
    /// The statements that record how the abandoned call `pending` ended.
    fn abandoned_lines(at: At<'_>, pending: &str) -> Vec<String>;
    /// The statements of a walk of a list to its end, or out of it early.
    fn walk_lines(at: At<'_>, walking: Walking<'_>) -> anyhow::Result<Vec<String>>;

    /// What the load of `locale` takes, as the step that makes it renderable.
    fn load_expr(p: &Planned, locale: &str) -> Result<String, Stop>;
    /// What the read `op` takes: a page of a list, or the items of a batch.
    fn read_expr(p: &Planned, op: &Op) -> Result<String, Stop> {
        Ok(match op {
            Op::ListNext { of, .. } => Self::next_expr(p, of)?,
            Op::ListFirstPage { of, .. } => {
                Self::taken(&format!("{}.{}()", var(of), p.row("list_call.first_page")?))
            }
            Op::BatchRead { of, .. } => Self::batch_expr(of),
            _ => return Err(no_read()),
        })
    }
    /// The projection of `v`, what the read `op` gave.
    fn read_shape(p: &Planned, op: &Op, v: &str) -> Result<String, Stop> {
        match op {
            Op::ListNext { .. } | Op::ListFirstPage { .. } => {
                Self::next_shape(p, v).map_err(Stop::from)
            }
            Op::BatchRead { .. } => Self::batch_shape(p, v),
            _ => Err(no_read()),
        }
    }
    /// A read of a list or a batch: a page, the next page, or a batch read to
    /// its end.
    fn read_lines(at: At<'_>) -> Result<Vec<String>, Stop> {
        let At { p, reference, name } = at;
        let of = read_of(&p.op).ok_or_else(no_read)?;
        let taken = Self::read_expr(p, &p.op)?;
        let shape = Self::read_shape(p, &p.op, Self::VALUE)?;
        Ok(Self::reading(p, reference, name, &taken, &shape, Some(of)))
    }
    /// The outcome of the spawned `run`, which the pending `of` holds.
    fn join_lines(at: At<'_>, of: &str, run: Option<&Op>) -> Result<Vec<String>, Stop> {
        let At { p, reference, name } = at;
        let pending = Self::pending(p, of)?;
        if p.golden_kind() == "abandoned" {
            return Ok(Self::abandoned_lines(at, &pending));
        }
        if let Some((run, list)) = run.and_then(|run| Some((run, read_of(run)?))) {
            let shaped = Self::read_shape(p, run, Self::VALUE)?;
            return Ok(Self::reading(
                p,
                reference,
                name,
                &pending,
                &shaped,
                Some(list),
            ));
        }
        let shaped = Self::golden_shape(p, Self::VALUE)?;
        Ok(Self::reading(p, reference, name, &pending, &shaped, None))
    }
    /// A call, a catalog load or a read of a list or a batch started without waiting.
    fn spawn_lines(&self, at: At<'_>, run: &Op) -> Result<Vec<String>, Stop> {
        let taken = match (invocation(run), run) {
            (Some(call), _) => self.call_taken(at.p, call)?,
            (None, Op::CatalogLoad { locale }) => Self::load_expr(at.p, locale)?,
            (None, _) => Self::read_expr(at.p, run)?,
        };
        Self::spawned(at, &taken)
    }

    /// Starts `run`, a call, a catalog load or a read of a list or a batch, without waiting.
    fn spawn(&self, at: At<'_>, run: &Op) -> anyhow::Result<Rendered> {
        rendered(self.spawn_lines(at, run))
    }
    /// Abandons the spawned call `of`; no other spawned op can be abandoned.
    fn call_abort(&self, at: At<'_>, of: &str) -> anyhow::Result<Rendered> {
        Ok(match at.p.spawned.as_ref().and_then(invocation) {
            Some(_) => Rendered::Lines(vec![Self::abort_statement(at.reference, of)]),
            None => Rendered::Unsupported("only a spawned call can be abandoned".into()),
        })
    }
    /// Takes the outcome of the spawned `run`; `None` when the program has no
    /// spawn of `of`.
    fn join(&self, at: At<'_>, of: &str, run: Option<&Op>) -> anyhow::Result<Rendered> {
        rendered(Self::join_lines(at, of, run))
    }
    fn list_next(&self, at: At<'_>, _of: &str) -> anyhow::Result<Rendered> {
        rendered(Self::read_lines(at))
    }
    fn list_first_page(&self, at: At<'_>, _of: &str) -> anyhow::Result<Rendered> {
        rendered(Self::read_lines(at))
    }
    fn batch_read(&self, at: At<'_>, _of: &str) -> anyhow::Result<Rendered> {
        rendered(Self::read_lines(at))
    }
    fn list_span(&self, at: At<'_>, of: &str) -> anyhow::Result<Rendered> {
        let At { p, reference, name } = at;
        let span = Self::taken(&format!("{}.{}", var(of), p.row("list_call.span")?));
        let shape = format!("Projector.span({})", Self::VALUE);
        Ok(Rendered::Lines(Self::reading(
            p, reference, name, &span, &shape, None,
        )))
    }
    fn walk(&self, at: At<'_>, walking: Walking<'_>) -> anyhow::Result<Rendered> {
        Ok(Rendered::Lines(Self::walk_lines(at, walking)?))
    }
}

fn file(path: &str, text: String) -> Generated {
    Generated {
        path: PathBuf::from(path),
        text,
    }
}

impl<S: Syntax> Emitter for S {
    fn target(&self) -> &'static str {
        S::TARGET
    }

    fn emit(&self, suite: &Suite) -> anyhow::Result<Vec<Generated>> {
        let support = self
            .support_files(&Globals::of(suite))?
            .into_iter()
            .map(|(path, text)| file(path, text))
            .collect();
        with_features(self, suite, support)
    }

    fn model(&self) -> Option<&Model> {
        Some(self.l2_model())
    }
}

/// `files` followed by one file per feature of `suite`.
fn with_features<S: Syntax>(
    syntax: &S,
    suite: &Suite,
    mut files: Vec<Generated>,
) -> anyhow::Result<Vec<Generated>> {
    for feature in &suite.features {
        let text = syntax.feature_file(suite, feature, &tests_of(syntax, feature)?)?;
        files.push(file(&S::test_path(&feature.name), text));
    }
    Ok(files)
}

/// The tests of `feature`, each followed by a blank line.
fn tests_of<S: Syntax>(syntax: &S, feature: &Feature) -> anyhow::Result<String> {
    let mut tests = String::new();
    for scenario in &feature.scenarios {
        let test = scenario_test(syntax, scenario)
            .with_context(|| format!("scenario `{}` of `{}`", scenario.slug, scenario.feature))?;
        tests.push_str(&test);
        tests.push('\n');
    }
    Ok(tests)
}

fn scenario_test<S: Syntax>(syntax: &S, scenario: &Scenario) -> anyhow::Result<String> {
    S::check_scenario(scenario)?;
    let frame = S::frame(scenario);
    let body = scenario_body(syntax, scenario, frame.first)?;
    let mut text = frame.head;
    push_indented(&mut text, &body, frame.indent);
    text.push_str(frame.foot);
    Ok(text)
}

/// What the whole suite's refusals are projected with.
pub(super) struct Globals {
    rows: BTreeMap<String, String>,
    pub locales: BTreeSet<String>,
}

impl Globals {
    pub(super) fn of(suite: &Suite) -> Self {
        let mut rows = BTreeMap::new();
        let mut locales = BTreeSet::new();
        for scenario in suite.scenarios() {
            for planned in scenario.ops() {
                for row in &planned.rows {
                    rows.insert(row.key.clone(), row.member.clone());
                }
                if planned.recorded
                    && let Some(golden) = &planned.golden
                {
                    formatted_locales(golden, &mut locales);
                }
            }
        }
        Self { rows, locales }
    }

    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.rows.get(key).map(String::as_str)
    }

    /// The rows a refusal projection reads that the members file does not lock.
    pub(super) fn missing(&self) -> Vec<&'static str> {
        [
            "error.detail",
            "error.format",
            "formatted.text",
            "formatted.hint",
        ]
        .into_iter()
        .filter(|key| self.get(key).is_none())
        .collect()
    }

    /// The refusal types the members file locks, each with its class.
    pub(super) fn classes(&self) -> Vec<(&str, &'static str)> {
        [
            ("error.call", "call"),
            ("error.list_failed", "page"),
            ("error.undecodable", "undecodable"),
            ("catalog.not_loaded", "format"),
        ]
        .into_iter()
        .filter_map(|(key, class)| self.get(key).map(|member| (member, class)))
        .collect()
    }
}

/// The locales a refusal an op gives is formatted in, as its own golden holds
/// them: none for an op the direct lane did not record.
pub(super) fn recorded_locales(p: &Planned) -> BTreeSet<String> {
    let mut locales = BTreeSet::new();
    if p.recorded
        && let Some(golden) = &p.golden
    {
        formatted_locales(golden, &mut locales);
    }
    locales
}

/// How a language writes the locale lists a refusal is formatted in.
pub(super) struct LocaleSyntax {
    /// A locale as a string literal.
    pub quote: fn(&str) -> String,
    /// The list literal of the comma-joined `items`.
    pub list: fn(&str) -> String,
    /// The locales of one member out of the comma-joined `table` of lists, at
    /// `index`.
    pub lookup: fn(&str, &str) -> String,
}

impl LocaleSyntax {
    fn literal<'a>(&self, locales: impl IntoIterator<Item = &'a String>) -> String {
        let items = locales
            .into_iter()
            .map(|locale| (self.quote)(locale))
            .collect::<Vec<_>>()
            .join(", ");
        (self.list)(&items)
    }

    /// The locales a refusal of `p` is formatted in, as a list literal: the
    /// ones its own golden holds, none for an op the direct lane did not
    /// record.
    pub(super) fn of(&self, p: &Planned) -> String {
        self.literal(&recorded_locales(p))
    }

    /// The locales the refusal of the member `index` of a concurrent or batch
    /// op is formatted in: its own, when the members record different ones, so
    /// no member projects text its golden does not hold.
    pub(super) fn at(&self, p: &Planned, index: &str) -> String {
        match member_locales(p) {
            None => self.of(p),
            Some(each) => {
                let table = each
                    .iter()
                    .map(|locales| self.literal(locales))
                    .collect::<Vec<_>>()
                    .join(", ");
                (self.lookup)(&table, index)
            }
        }
    }
}

/// The locales each member of a concurrent or batch op formats its own
/// refusal in, when the members differ: a member projects in the locales it
/// recorded and no others. `None` when every member holds the locales the op
/// holds, or the op has no members. A member that holds no refusal (a found
/// value) formats nothing and takes no part in the comparison.
pub(super) fn member_locales(p: &Planned) -> Option<Vec<BTreeSet<String>>> {
    if !p.recorded {
        return None;
    }
    let members = p.golden.as_ref()?.get("of")?.as_array()?;
    let each: Vec<(bool, BTreeSet<String>)> = members
        .iter()
        .map(|member| {
            let mut locales = BTreeSet::new();
            formatted_locales(member, &mut locales);
            let refuses = member.get("kind").and_then(Value::as_str) == Some("refused");
            (refuses || !locales.is_empty(), locales)
        })
        .collect();
    let refusals: Vec<&BTreeSet<String>> = each
        .iter()
        .filter(|(refuses, _)| *refuses)
        .map(|(_, locales)| locales)
        .collect();
    refusals
        .windows(2)
        .any(|pair| pair[0] != pair[1])
        .then(|| each.into_iter().map(|(_, locales)| locales).collect())
}

pub(super) fn formatted_locales(golden: &Value, out: &mut BTreeSet<String>) {
    match golden {
        Value::Object(map) => {
            if let Some(Value::Object(locales)) = map.get("formatted") {
                out.extend(locales.keys().cloned());
            }
            for value in map.values() {
                formatted_locales(value, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| formatted_locales(item, out)),
        _ => {}
    }
}

/// The name of the value an op id gives.
pub(super) fn var(id: &str) -> String {
    let clean: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("r_{clean}")
}

/// The name an op binds its outcome to: the one its id gives, or one of its
/// position when it has no id. An id that names nothing is refused: a statement
/// binding an empty name is no statement.
fn binding(p: &Planned) -> anyhow::Result<String> {
    let name = match p.op.id() {
        Some("") => bail!("op {} `{}` has an empty id", p.index, p.name),
        Some(id) => var(id),
        None => format!("r_{}", p.index),
    };
    Ok(name)
}

fn tag<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        _ => String::new(),
    }
}

impl Invocation<'_> {
    /// The request fields as arguments, in the order the wrappers declare the
    /// parameters.
    pub(super) fn arguments(self, model: &Model) -> anyhow::Result<Vec<Bound>> {
        let client = format!("{}Client", pascal(&tag(&self.client)));
        ordered_args(model, &client, self.method, self.args)
    }
}

/// A host token source as the kit names it, with what its mode carries.
pub(super) struct SourceCall<'a> {
    pub name: &'static str,
    pub delay_ms: Option<u64>,
    /// The subject and the org it turns to.
    pub identity: Option<(&'a str, &'a str)>,
    /// The header it answers beside its credential.
    pub header: Option<&'a str>,
}

impl<'a> SourceCall<'a> {
    pub(super) fn of(mode: &'a SourceMode) -> Self {
        let header = match mode {
            SourceMode::AnswersWithHeader { name } => Some(name.as_str()),
            _ => None,
        };
        let (name, delay_ms, identity) = match mode {
            SourceMode::AnswersWithHeader { .. } => ("answers_with_header", None, None),
            SourceMode::AnswersAfter { ms } => ("answers_after", Some(*ms), None),
            SourceMode::Rejects => ("rejects", None, None),
            SourceMode::CannotAnswer => ("cannot_answer", None, None),
            SourceMode::SignOut => ("sign_out", None, None),
            SourceMode::RefreshSame => ("refresh_same", None, None),
            SourceMode::RefreshTo { subject, org } => {
                ("refresh_to", None, Some((subject.as_str(), org.as_str())))
            }
            SourceMode::ChangesBeforeSend { subject, org } => (
                "changes_before_send",
                None,
                Some((subject.as_str(), org.as_str())),
            ),
        };
        Self {
            name,
            delay_ms,
            identity,
            header,
        }
    }
}

fn kind_of(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Sdk => "sdk",
        OpKind::Host => "host",
        OpKind::Expect => "expect",
        OpKind::Fixture | OpKind::Gate => "fixture",
    }
}

/// The row an op's evidence line names: the first that is not a support row.
fn member_of(p: &Planned) -> Option<&str> {
    const SUPPORT: [&str; 9] = [
        "idiom.",
        "arg.",
        "trace.",
        "client.",
        "page.",
        "error.",
        "formatted.",
        "open.options",
        "open.default_page_size",
    ];
    p.rows
        .iter()
        .find(|row| !SUPPORT.iter().any(|prefix| row.key.starts_with(prefix)))
        .map(|row| row.member.as_str())
}

fn op_ref<S: Syntax>(step: &Step, p: &Planned) -> String {
    let mut fields = vec![
        ("step", step.index.to_string()),
        ("stepText", S::string(&step.text)),
        ("index", p.index.to_string()),
        ("op", S::string(&p.name)),
        ("kind", S::string(kind_of(p.kind))),
    ];
    if let Some(member) = member_of(p) {
        fields.push(("member", S::string(member)));
    }
    if let Some(idiom) = p.idiom {
        fields.push(("idiom", S::string(idiom)));
    }
    S::reference(&fields)
}

/// The statements of `scenario` after `first`, up to the first op the target
/// cannot render.
fn scenario_body<S: Syntax>(
    syntax: &S,
    scenario: &Scenario,
    first: &str,
) -> anyhow::Result<Vec<String>> {
    let mut body: Vec<String> = vec![first.to_owned()];
    let mut context = Context::default();
    let counts_connections = scenario
        .steps
        .iter()
        .flat_map(|step| &step.ops)
        .any(|p| fixture_json(&p.op).is_some_and(|fixture| fixture["op"] == "alt_connections"));
    'steps: for step in &scenario.steps {
        for p in &step.ops {
            let reference = op_ref::<S>(step, p);
            if let Some(unsupported) = &p.unsupported {
                body.push(S::unsupported(
                    &reference,
                    &format!("{} (row {})", unsupported.reason, unsupported.row),
                ));
                break 'steps;
            }
            let canary = scenario.canary == Some(p.index);
            match render(syntax, p, &reference, canary, &context)? {
                Rendered::Lines(mut lines) => {
                    if counts_connections
                        && matches!(
                            p.op,
                            Op::Open {
                                base: Base::Alt,
                                ..
                            }
                        )
                    {
                        S::before_counted_open(&mut lines);
                    }
                    body.extend(lines);
                }
                Rendered::Unsupported(why) => {
                    body.push(S::unsupported(&reference, &why));
                    break 'steps;
                }
            }
            context.note(p);
        }
    }
    Ok(body)
}

/// The cache expectation `p`, when it is one.
fn cache<S: Syntax>(
    syntax: &S,
    p: &Planned,
    reference: &str,
    runner: &str,
    context: &Context<'_>,
) -> anyhow::Result<Option<Rendered>> {
    let Op::ExpectCache {
        client,
        method,
        args,
        holds,
        who,
    } = &p.op
    else {
        return Ok(None);
    };
    let Some((opened, base, default_page_size)) = context.opened else {
        return Ok(Some(Rendered::Unsupported(
            "no SDK is open before the cache expectation".into(),
        )));
    };
    let sign_in = |subject: &str, org: &str| {
        S::host_call(&Op::HostCaller {
            subject: subject.to_owned(),
            org: org.to_owned(),
            bearer: None,
        })
        .ok_or_else(|| anyhow!("the {} host kit signs in no caller", S::LANGUAGE))
    };
    let ask = who
        .as_ref()
        .map(|who| sign_in(&who.subject, &who.org))
        .transpose()?;
    // The caller who asked gives way to the current one, as the direct lane
    // signs it in again only when the two differ.
    let back = match (who, context.caller) {
        (Some(who), Some((subject, org))) if who.subject != subject || who.org != org => {
            Some(sign_in(subject, org)?)
        }
        _ => None,
    };
    let probe = Probe {
        opened,
        base,
        default_page_size,
        run: Invocation {
            sdk: "cache.sdk",
            client: *client,
            method,
            args,
            trace: None,
        },
        holds: *holds,
        ask,
        back,
        mark: S::json_string(&json!({"op": "mark"})),
        revision: S::json_string(&json!({"op": "revision", "carried": holds})),
    };
    let at = At {
        p,
        reference,
        name: "",
    };
    syntax.cache(at, runner, probe).map(Some)
}

/// Appends every line of `body` to `text`, behind `indent`.
fn push_indented(text: &mut String, body: &[String], indent: &str) {
    for line in body {
        for part in line.lines() {
            text.push_str(indent);
            text.push_str(part);
            text.push('\n');
        }
    }
}

fn render<S: Syntax>(
    syntax: &S,
    p: &Planned,
    reference: &str,
    canary: bool,
    context: &Context<'_>,
) -> anyhow::Result<Rendered> {
    if let Some(call) = S::host_call(&p.op) {
        return Ok(Rendered::Lines(vec![S::host_statement(reference, &call)]));
    }
    if let Some(fixture) = fixture_json(&p.op) {
        return Ok(Rendered::Lines(vec![S::fixture_statement(
            reference,
            &S::json_string(&fixture),
        )]));
    }
    // A statement runs as the op, or as the designated op of a canary, which
    // goes red by assertion.
    let runner = if canary { "canary" } else { "op" };
    if let Some(rendered) = cache(syntax, p, reference, runner, context)? {
        return Ok(rendered);
    }
    if let Some(inner) = expectation::<S>(p)? {
        let Judged::Call(inner) = inner;
        return Ok(Rendered::Lines(vec![S::run_statement(
            runner, reference, &inner,
        )]));
    }
    let name = binding(p)?;
    let at = At {
        p,
        reference,
        name: &name,
    };
    if let Some(rendered) = opens(syntax, at)? {
        return Ok(rendered);
    }
    if let Some(rendered) = calls(syntax, at)? {
        return Ok(rendered);
    }
    if let Some(rendered) = lists(syntax, at)? {
        return Ok(rendered);
    }
    if let Some(rendered) = streams(syntax, at)? {
        return Ok(rendered);
    }
    bail!("the {} emitter does not render `{}`", S::LANGUAGE, p.name)
}

/// The ops that open a handle.
fn opens<S: Syntax>(syntax: &S, at: At<'_>) -> anyhow::Result<Option<Rendered>> {
    Ok(Some(match &at.p.op {
        Op::Open {
            base,
            default_page_size,
            ..
        } => syntax.open(at, *base, *default_page_size)?,
        Op::OpenClient { base, client, .. } => syntax.open_client(at, *base, *client)?,
        Op::ListOpen {
            sdk,
            client,
            method,
            args,
            page_size,
            prefetch,
            trace,
            ..
        } => syntax.list_open(
            at,
            Invocation {
                sdk,
                client: *client,
                method,
                args,
                trace: trace.as_deref(),
            },
            Paging {
                size: *page_size,
                prefetch: *prefetch,
            },
        )?,
        Op::BatchOpen { sdk, ids, .. } => syntax.batch_open(at, sdk, &json!(ids))?,
        Op::WatchOpen { sdk, ticks, .. } => syntax.watch_open(at, sdk, *ticks)?,
        _ => return Ok(None),
    }))
}

/// The ops that call the SDK once, or wait for such a call.
fn calls<S: Syntax>(syntax: &S, at: At<'_>) -> anyhow::Result<Option<Rendered>> {
    Ok(Some(match &at.p.op {
        call @ Op::Call { .. } => match invocation(call) {
            Some(run) => syntax.call(at, run)?,
            None => return Ok(None),
        },
        Op::CallConcurrent {
            sdk,
            client,
            method,
            args,
            n,
            ..
        } => syntax.call_concurrent(
            at,
            Invocation {
                sdk,
                client: *client,
                method,
                args,
                trace: None,
            },
            *n,
        )?,
        Op::CallEach {
            sdk,
            client,
            method,
            each,
            ..
        } => {
            let runs: Vec<_> = each
                .iter()
                .map(|args| Invocation {
                    sdk,
                    client: *client,
                    method,
                    args,
                    trace: None,
                })
                .collect();
            syntax.call_each(at, &runs)?
        }
        Op::CallUntilRefused {
            sdk,
            client,
            method,
            args,
            max,
            ..
        } => syntax.call_until_refused(
            at,
            Invocation {
                sdk,
                client: *client,
                method,
                args,
                trace: None,
            },
            *max,
        )?,
        Op::Sync { function, args, .. } => syntax.sync(at, *function, args)?,
        Op::HostRemember { sdk, widget, .. } => syntax.remember(at, sdk, widget)?,
        Op::CatalogRender {
            of,
            locale,
            time_zone,
            ..
        } => syntax.catalog_render(at, of, locale, time_zone.as_deref())?,
        Op::CatalogLoad { locale } => syntax.catalog_load(at, locale)?,
        Op::CatalogChunks { id } => syntax.catalog_chunks(at, id)?,
        Op::Spawn { run, .. } => syntax.spawn(at, run)?,
        Op::CallAbort { of } => syntax.call_abort(at, of)?,
        Op::Join { of, .. } => syntax.join(at, of, at.p.spawned.as_ref())?,
        _ => return Ok(None),
    }))
}

/// The call `op` makes, when it is one.
pub(super) fn invocation(op: &Op) -> Option<Invocation<'_>> {
    let Op::Call {
        sdk,
        client,
        method,
        args,
        trace,
        ..
    } = op
    else {
        return None;
    };
    Some(Invocation {
        sdk,
        client: *client,
        method,
        args,
        trace: trace.as_deref(),
    })
}

/// The ops that read, walk or steer a list.
fn lists<S: Syntax>(syntax: &S, at: At<'_>) -> anyhow::Result<Option<Rendered>> {
    Ok(Some(match &at.p.op {
        Op::ListNext { of, .. } => syntax.list_next(at, of)?,
        Op::ListFirstPage { of, .. } => syntax.list_first_page(at, of)?,
        Op::ListWithPrefetch { of, pages } => syntax.list_with_prefetch(at, of, *pages)?,
        Op::ListResumeAt { of, cursor } => syntax.list_resume_at(at, of, cursor)?,
        Op::ListCancel { of } => syntax.list_cancel(at, of)?,
        Op::ListSpan { of, .. } => syntax.list_span(at, of)?,
        Op::Walk {
            of,
            by,
            leave_after,
            ..
        } => syntax.walk(
            at,
            Walking {
                of,
                by_pages: matches!(by, By::Pages),
                leave_after: *leave_after,
            },
        )?,
        _ => return Ok(None),
    }))
}

/// The ops that read a batch or a stream, and the ones that tidy up.
fn streams<S: Syntax>(syntax: &S, at: At<'_>) -> anyhow::Result<Option<Rendered>> {
    Ok(Some(match &at.p.op {
        Op::BatchRead { of, .. } => syntax.batch_read(at, of)?,
        Op::WatchNext { of, .. } => syntax.watch_next(at, of)?,
        Op::WatchCollect {
            of, leave_after, ..
        } => syntax.watch_collect(at, of, *leave_after)?,
        Op::Release { gc } => syntax.release(at, *gc)?,
        Op::Wait { ms } => syntax.wait(at, *ms)?,
        _ => return Ok(None),
    }))
}

fn fixture_json(op: &Op) -> Option<Value> {
    Some(match op {
        Op::Fixture { json } => json.clone(),
        Op::GateHold { nth } => json!({"op": "hold", "nth": nth}),
        Op::GateAwaitHeld => json!({"op": "await_held"}),
        Op::GateRelease => json!({"op": "release"}),
        Op::GateSettle { quiet_ms } => json!({"op": "settle", "quiet_ms": quiet_ms}),
        _ => return None,
    })
}

impl Planned {
    /// The member the row `key` names.
    pub(super) fn row(&self, key: &str) -> anyhow::Result<&str> {
        self.rows
            .iter()
            .find(|row| row.key == key)
            .map(|row| row.member.as_str())
            .ok_or_else(|| anyhow!("op {} `{}` has no row `{key}`", self.index, self.name))
    }

    /// What the golden outcome says the outcome is.
    pub(super) fn golden_kind(&self) -> &str {
        self.golden
            .as_ref()
            .and_then(|golden| golden.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("unit")
    }

    /// What the items of the list this op opens, reads or walks are judged by.
    pub(super) fn list_item(&self) -> anyhow::Result<&'static ListItem> {
        self.item.ok_or_else(|| {
            anyhow!(
                "op {} `{}` pages a list whose items the item table does not name",
                self.index,
                self.name
            )
        })
    }

    /// The member of the SDK that gives the client `client`.
    pub(super) fn client_member(&self, client: &impl serde::Serialize) -> anyhow::Result<&str> {
        self.row(&format!("client.{}", tag(client)))
    }

    /// The member that opens the client `client` alone.
    pub(super) fn client_open_member(
        &self,
        client: &impl serde::Serialize,
    ) -> anyhow::Result<&str> {
        self.row(&format!("open.{}", tag(client)))
    }

    /// The member of the static export `function` and its arguments in
    /// parameter order.
    pub(super) fn sync_export(
        &self,
        function: SyncFn,
        args: &Value,
    ) -> anyhow::Result<(&str, Vec<Bound>)> {
        let member = self.row(function.rows().1)?;
        let bound = ordered_names(&format!("`{member}`"), function.params(), args)?;
        Ok((member, bound))
    }

    pub(super) fn golden_has_refusal(&self) -> bool {
        self.golden.as_ref().is_some_and(has_refused_outcome)
    }
}

/// `Judge.call(out, "of", rest...)`.
fn judge<S: Syntax>(call: &str, of: &str, rest: &[String]) -> Judged {
    let mut text = format!("Judge.{call}(out, {}", S::string(of));
    for argument in rest {
        text.push_str(", ");
        text.push_str(argument);
    }
    text.push(')');
    Judged::Call(text)
}

/// The judgement of the calls of `of`: each holds `each`; with `in_order`, the
/// call at each position also holds the fields at that position, and with
/// `answered`, only that many were answered before the last, refused, one.
fn values_judged<S: Syntax>(
    of: &str,
    each: &Value,
    answered: Option<u32>,
    in_order: &[Value],
) -> anyhow::Result<Judged> {
    let mut rest = vec![S::json_string(each)];
    if in_order.is_empty() {
        rest.extend(answered.map(|count| count.to_string()));
        return Ok(judge::<S>("values", of, &rest));
    }
    anyhow::ensure!(
        answered.is_none(),
        "`{of}` is judged in order and by the calls answered before a refusal"
    );
    rest.push(S::json_string(&Value::Array(in_order.to_vec())));
    Ok(judge::<S>("valuesInOrder", of, &rest))
}

/// What `p` expects, when it is an expectation.
fn expectation<S: Syntax>(p: &Planned) -> anyhow::Result<Option<Judged>> {
    let judge = judge::<S>;
    let json_string = S::json_string;
    let host = S::HOST;
    Ok(Some(match &p.op {
        Op::ExpectValue { of, fields } => judge("value", of, &[json_string(fields)]),
        Op::ExpectValues {
            of,
            each,
            answered,
            in_order,
        } => values_judged::<S>(of, each, *answered, in_order)?,
        Op::ExpectStatic { of, eq } => judge("static", of, &[json_string(eq)]),
        Op::ExpectPages { of, eq } => judge("pages", of, &[json_string(eq)]),
        Op::ExpectItems { of, eq } => judge("items", of, &[json_string(eq)]),
        Op::ExpectPage {
            of,
            numbers,
            has_next,
        } => judge(
            "page",
            of,
            &[
                numbers.as_ref().map_or("null".to_owned(), json_string),
                has_next.map_or("null".to_owned(), |flag| flag.to_string()),
            ],
        ),
        Op::ExpectFromCache { of, is } => {
            judge("fromCache", of, &[matches!(is, Cached::All).to_string()])
        }
        Op::ExpectOver { of } => judge("over", of, &[]),
        Op::ExpectTicks { of, eq } => judge("ticks", of, &[json_string(eq)]),
        Op::ExpectBatch { of, eq, in_order } => {
            judge("batch", of, &[json_string(eq), in_order.to_string()])
        }
        Op::ExpectError { of, check } => {
            let claim = serde_json::to_value(check).context("an error expectation")?;
            judge("error", of, &[json_string(&claim)])
        }
        Op::ExpectNoError { of } => judge("noError", of, &[]),
        Op::ExpectSpan { of, is } => {
            let is = match is {
                SpanIs::Present => "present".to_owned(),
                SpanIs::Absent => "absent".to_owned(),
                SpanIs::SameAs { of } => format!("same:{of}"),
            };
            judge("span", of, &[S::string(&is)])
        }
        Op::ExpectHost { told, refreshed } => {
            let told = told.map_or("null".to_owned(), S::long);
            let refreshed = refreshed.map_or("null".to_owned(), S::long);
            Judged::Call(format!(
                "Judge.host({host}.told, {host}.refreshed, {told}, {refreshed}, {host}.asked)"
            ))
        }
        Op::ExpectTracer {
            spans,
            all_ended,
            carried,
        } => {
            let spans = serde_json::to_value(spans).context("tracer spans")?;
            let all_ended = all_ended.as_deref().map_or("null".to_owned(), S::string);
            let seen = if *carried == Some(true) {
                S::fixture_query(&json_string(&json!({"op": "traceparents"})))
            } else {
                "null".to_owned()
            };
            Judged::Call(format!(
                "Judge.tracer(out, {host}.spans(), {}, {all_ended}, {seen})",
                json_string(&spans)
            ))
        }
        Op::ExpectSpansOmit { baggage } => Judged::Call(format!(
            "Judge.spansOmit({host}.spanTexts(), {})",
            S::string(baggage)
        )),
        Op::ExpectSurface { member, kind } => Judged::Call(format!(
            "Judge.surface({}, {}, {}, {}, {})",
            S::string(p.row(&surface_row(p)?)?),
            S::string(
                p.declared
                    .as_deref()
                    .context("`expect.surface` has no declared kind")?
            ),
            S::string(kind),
            S::string(member),
            S::surface_roots(p)?,
        )),
        _ => return Ok(None),
    }))
}

/// The only row an `expect.surface` op resolved.
pub(super) fn surface_row(p: &Planned) -> anyhow::Result<String> {
    p.rows
        .first()
        .map(|row| row.key.clone())
        .ok_or_else(|| anyhow!("`expect.surface` resolved no row"))
}

/// The fixtures the tests of the syntaxes share.
#[cfg(test)]
pub(super) mod testing {
    use api_bones_sdk_model::Model;
    use api_bones_sdk_testkit::program::{Base, Client, Op};
    use serde_json::{Value, json};

    use super::{At, Invocation, Planned, Rendered, Stop, Syntax, read_of, rendered};

    /// A compacted run stays one segment in the literal of `S`, and `host_kit`
    /// expands it with `expansion`.
    pub(in super::super) fn assert_runs_stay_segments<S: Syntax>(host_kit: &str, expansion: &str) {
        let mut golden = json!({"items": (1..=200_000).collect::<Vec<u32>>()});
        api_bones_sdk_testkit::golden::compact(&mut golden);
        let literal = S::json_string(&golden);
        assert!(literal.contains("seq") && literal.contains("200000"));
        assert!(literal.len() < 64, "unrolled: {} bytes", literal.len());
        assert!(host_kit.contains("Segments.expand("));
        assert!(host_kit.contains(expansion));
    }

    /// A recorded refusal formatted in each of `locales`.
    pub(in super::super) fn refused_in(locales: &[&str]) -> Value {
        let formatted: serde_json::Map<String, Value> = locales
            .iter()
            .map(|locale| ((*locale).to_owned(), json!({})))
            .collect();
        json!({"kind": "refused", "refusal": {"formatted": formatted}})
    }

    /// The golden of a batch read: one found widget, then one refusal per
    /// entry of `each`, formatted in that entry's locales.
    pub(in super::super) fn widget_then_refusals(each: &[&[&str]]) -> Value {
        let mut of = vec![json!({"kind": "value", "message": "contract.sdk.v1.Widget"})];
        of.extend(each.iter().map(|locales| refused_in(locales)));
        json!({"kind": "values", "of": of})
    }

    /// A concurrent read of two widgets, each member refused in the locales of
    /// its entry of `members`, over the `rows` of a syntax.
    pub(in super::super) fn concurrent_planned(
        rows: &[(&str, &str)],
        members: &[&[&str]],
    ) -> Planned {
        let golden = json!({
            "kind": "values",
            "of": members.iter().map(|locales| refused_in(locales)).collect::<Vec<_>>(),
        });
        let op = Op::CallConcurrent {
            id: "o3".into(),
            sdk: "o1".into(),
            client: Client::Widgets,
            method: "get_widget".into(),
            args: json!({"id": "w1"}),
            n: 2,
        };
        planned(op, Some(golden), rows, None)
    }

    /// The `get_widget` call of `args`.
    pub(in super::super) fn get_widget(args: &Value) -> Invocation<'_> {
        Invocation {
            sdk: "o1",
            client: Client::Widgets,
            method: "get_widget",
            args,
            trace: None,
        }
    }

    /// The model of the exports the tests call.
    pub(in super::super) fn clients() -> Model {
        Model::from_source(super::super::suite::testing::CLIENTS).expect("a model")
    }

    /// A `Planned` op for the tests of the syntaxes.
    pub(in super::super) fn planned(
        op: Op,
        golden: Option<Value>,
        rows: &[(&str, &str)],
        declared: Option<&str>,
    ) -> Planned {
        Planned {
            index: 0,
            op,
            name: "n".into(),
            kind: api_bones_sdk_testkit::program::OpKind::Sdk,
            idiom: None,
            rows: rows
                .iter()
                .map(|(key, member)| super::super::members::Row {
                    key: (*key).into(),
                    member: (*member).into(),
                })
                .collect(),
            recorded: golden.is_some(),
            golden,
            unsupported: None,
            declared: declared.map(Into::into),
            item: None,
            spawned: None,
            baggage: None,
        }
    }

    /// A suite of one scenario holding `steps`.
    pub(in super::super) fn suite_with_steps(
        steps: Vec<super::super::suite::Step>,
    ) -> super::super::suite::Suite {
        use super::super::suite::{Feature, Scenario, Suite};
        Suite {
            program_sha256: "p".into(),
            golden_set_sha256: "g".into(),
            features: vec![Feature {
                name: "f".into(),
                scenarios: vec![Scenario {
                    feature: "f".into(),
                    slug: "s".into(),
                    title: "S".into(),
                    canary: None,
                    steps,
                }],
            }],
            scope: std::collections::BTreeMap::new(),
        }
    }

    /// A suite of one scenario whose one step lowers to `ops`.
    pub(in super::super) fn suite_of(ops: Vec<Planned>) -> super::super::suite::Suite {
        use super::super::suite::Step;
        suite_with_steps(vec![Step {
            index: 0,
            text: "t".into(),
            when_block: None,
            ops,
        }])
    }

    /// An open op whose golden outcome is `golden`.
    pub(in super::super) fn open(golden: Value) -> Planned {
        planned(
            Op::Open {
                id: "o1".into(),
                base: Base::None,
                default_page_size: None,
            },
            Some(golden),
            &[],
            None,
        )
    }

    /// The op the JSON `json` is.
    pub(in super::super) fn op(json: Value) -> Op {
        serde_json::from_value(json).expect("an op")
    }

    /// `p` as the op being rendered, whose evidence is `ref`.
    pub(in super::super) fn at(p: &Planned) -> At<'_> {
        At {
            p,
            reference: "ref",
            name: "r_o9",
        }
    }

    /// `op` over the list of numbers, resolved to the `rows` of a syntax.
    pub(in super::super) fn numbers(
        rows: &[(&str, &str)],
        op: Op,
        golden: Option<Value>,
    ) -> Planned {
        let mut p = planned(op, golden, rows, None);
        p.item = api_bones_sdk_testkit::program::list_item("list");
        p
    }

    pub(in super::super) fn next() -> Op {
        op(json!({"op": "list.next", "id": "o3", "of": "o2"}))
    }

    pub(in super::super) fn first_page() -> Op {
        op(json!({"op": "list.first_page", "id": "o3", "of": "o2"}))
    }

    pub(in super::super) fn batch_read() -> Op {
        op(json!({"op": "batch.read", "id": "o3", "of": "o2"}))
    }

    pub(in super::super) fn call_abort() -> Op {
        op(json!({"op": "call.abort", "of": "o4"}))
    }

    pub(in super::super) fn join() -> Op {
        Op::Join {
            id: "o6".into(),
            of: "o4".into(),
        }
    }

    /// The lines of a rendering that rendered.
    pub(in super::super) fn text(rendered: anyhow::Result<Rendered>) -> String {
        match rendered.expect("a rendering") {
            Rendered::Lines(lines) => lines.join("\n"),
            Rendered::Unsupported(why) => panic!("unsupported: {why}"),
        }
    }

    /// The line of a rendering that stopped.
    pub(in super::super) fn why(rendered: anyhow::Result<Rendered>) -> String {
        match rendered.expect("a rendering") {
            Rendered::Lines(lines) => panic!("rendered: {lines:?}"),
            Rendered::Unsupported(why) => why,
        }
    }

    /// The text of a rendering that did not stop.
    pub(in super::super) fn got(result: Result<String, Stop>) -> String {
        match result {
            Ok(text) => text,
            Err(Stop::Unsupported(why)) => panic!("unsupported: {why}"),
            Err(Stop::Failed(error)) => panic!("failed: {error}"),
        }
    }

    /// What stopped a rendering: its line, or its failure.
    pub(in super::super) fn stopped(result: Result<String, Stop>) -> String {
        match result {
            Ok(text) => panic!("rendered: {text}"),
            Err(Stop::Unsupported(why)) => why,
            Err(Stop::Failed(error)) => error.to_string(),
        }
    }

    /// A spawn of the op the JSON `run` is, and that op.
    pub(in super::super) fn spawn_of(run: Value) -> (Op, Op) {
        let run = op(run);
        (
            Op::Spawn {
                id: "o4".into(),
                run: Box::new(run.clone()),
            },
            run,
        )
    }

    /// `text` holds every one of `parts`.
    pub(in super::super) fn contains_all(text: &str, parts: &[&str]) {
        for part in parts {
            assert!(text.contains(part), "`{part}` is not in:\n{text}");
        }
    }

    /// An op that reads nothing is no read in `S`: it takes nothing, projects
    /// nothing and renders as the line that says so. `rows` are the rows of `S`.
    pub(in super::super) fn only_reads_are_read<S: Syntax>(rows: &[(&str, &str)]) {
        const ONLY: &str = "only a call or a read";
        let p = numbers(rows, next(), None);
        let wait = Op::Wait { ms: 1 };
        assert!(stopped(S::read_expr(&p, &wait)).contains(ONLY));
        assert!(stopped(S::read_shape(&p, &wait, S::VALUE)).contains(ONLY));
        let idle = numbers(rows, wait, None);
        assert!(why(rendered(S::read_lines(at(&idle)))).contains(ONLY));
    }

    /// `syntax` abandons a spawned call with the line holding `abort`, abandons
    /// nothing else, and joins the abandoned call with lines holding every one
    /// of `joined`. `rows` are the rows of `syntax`.
    pub(in super::super) fn assert_call_abandonment<S: Syntax>(
        syntax: &S,
        rows: &[(&str, &str)],
        abort: &str,
        joined: &[&str],
    ) {
        let (_, call) = spawn_of(json!({
            "op": "call", "id": "o5", "sdk": "o1", "client": "widgets",
            "method": "get_widget", "args": {"id": "w1"}
        }));
        let mut p = numbers(rows, call_abort(), None);
        p.spawned = Some(call.clone());
        contains_all(&text(syntax.call_abort(at(&p), "o4")), &[abort]);
        p.spawned = Some(next());
        assert!(why(syntax.call_abort(at(&p), "o4")).contains("only a spawned call"));
        let p = numbers(rows, join(), Some(json!({"kind": "abandoned"})));
        contains_all(&text(syntax.join(at(&p), "o4", Some(&call))), joined);
    }

    #[test]
    fn a_read_names_the_list_or_the_batch_it_reads() {
        assert_eq!(read_of(&next()), Some("o2"));
        assert_eq!(read_of(&first_page()), Some("o2"));
        assert_eq!(read_of(&batch_read()), Some("o2"));
        assert_eq!(read_of(&Op::Wait { ms: 1 }), None);
    }

    /// The statement that judges `fields` of an outcome in `S`.
    fn judged_value<S: Syntax>(fields: Value) -> String {
        let p = planned(
            Op::ExpectValue {
                of: "o2".into(),
                fields,
            },
            None,
            &[],
            None,
        );
        let Some(super::Judged::Call(statement)) = super::expectation::<S>(&p).unwrap() else {
            panic!("an expected value is an expectation");
        };
        statement
    }

    #[test]
    fn an_expected_value_judges_the_fields_the_plan_holds_with_no_marker_left() {
        use super::super::kotlin::Kotlin;
        use super::super::ts::TypeScript;

        let fields = json!({"text": "Widget verrouillé par ada", "hint": "h"});
        for statement in [
            judged_value::<TypeScript>(fields.clone()),
            judged_value::<Kotlin>(fields.clone()),
        ] {
            contains_all(
                &statement,
                &["Judge.value(out, \"o2\", ", "Widget verrouillé par ada"],
            );
            assert!(!statement.contains("catalog_title"), "{statement}");
        }
    }

    #[test]
    fn expected_values_are_judged_in_order_only_when_the_plan_names_an_order() {
        use super::super::ts::TypeScript;

        let judged = |answered: Option<u32>, in_order: Vec<Value>| {
            let p = planned(
                Op::ExpectValues {
                    of: "o2".into(),
                    each: json!({"name": "A"}),
                    answered,
                    in_order,
                },
                None,
                &[],
                None,
            );
            super::expectation::<TypeScript>(&p)
        };
        let Ok(Some(super::Judged::Call(plain))) = judged(Some(2), Vec::new()) else {
            panic!("expected values are an expectation");
        };
        assert!(plain.starts_with("Judge.values(out, \"o2\", "), "{plain}");
        assert!(plain.ends_with(", 2)"), "{plain}");
        let Ok(Some(super::Judged::Call(ordered))) = judged(None, vec![json!({"id": "w1"})]) else {
            panic!("expected values in order are an expectation");
        };
        contains_all(&ordered, &["Judge.valuesInOrder(out, \"o2\", ", "w1"]);
        assert!(judged(Some(1), vec![json!({"id": "w1"})]).is_err());
    }

    #[test]
    fn a_concurrent_call_is_one_call_of_the_same_request_per_copy() {
        use super::super::ts::TypeScript;

        let rows = [
            ("idiom.unary", "unary"),
            ("idiom.concurrent", "all"),
            ("client.widgets", "widgets"),
            ("call.get_widget", "getWidget"),
        ];
        let p = concurrent_planned(&rows, &[&["en"], &["en"], &["en"]]);
        let ts = TypeScript::new(clients(), "MIT".to_owned());
        let shown = text(ts.call_concurrent(at(&p), get_widget(&json!({"id": "w1"})), 3));
        assert_eq!(shown.matches("getWidget(\"w1\")").count(), 3, "{shown}");
    }

    #[test]
    fn an_omitted_baggage_is_judged_against_what_the_tracer_was_handed() {
        use super::super::ts::TypeScript;

        let p = planned(
            Op::ExpectSpansOmit {
                baggage: "tier=gold".into(),
            },
            None,
            &[],
            None,
        );
        let Some(super::Judged::Call(statement)) = super::expectation::<TypeScript>(&p).unwrap()
        else {
            panic!("an omitted baggage is an expectation");
        };
        contains_all(
            &statement,
            &["Judge.spansOmit(sc.host.spanTexts(), ", "tier=gold"],
        );
    }

    #[test]
    fn a_stop_renders_as_its_line_or_fails() {
        let line = rendered(Err(Stop::Unsupported("why".into())));
        assert_eq!(why(line), "why");
        let failed = rendered(Err(Stop::from(anyhow::anyhow!("broken"))));
        assert_eq!(failed.err().expect("a failure").to_string(), "broken");
        let lines = rendered(Ok(vec!["a".into(), "b".into()]));
        assert_eq!(text(lines), "a\nb");
    }

    #[test]
    fn the_catalog_ops_render_through_the_syntax_and_the_chunk_read_is_typescript_only() {
        use super::super::kotlin::Kotlin;
        use super::super::ts::TypeScript;
        use api_bones_sdk_model::Model;

        let kotlin = Kotlin::new(Model::default(), "MIT".to_owned());
        let ts = TypeScript::new(Model::default(), "MIT".to_owned());
        let render = Op::CatalogRender {
            id: "o2".into(),
            of: "o1".into(),
            locale: "fr".into(),
            time_zone: None,
        };
        let value = json!({"kind": "value", "message": "bones.sdk.v1.FormattedError"});
        let p = planned(
            render,
            Some(value),
            &[
                ("catalog.render", "formatError"),
                ("catalog.load", "loadErrorCatalog"),
            ],
            None,
        );
        let lines = |rendered: Option<Rendered>| match rendered.expect("an op that renders") {
            Rendered::Lines(lines) => lines.join("\n"),
            Rendered::Unsupported(why) => panic!("unsupported: {why}"),
        };
        let shown = lines(super::calls(&kotlin, at(&p)).unwrap());
        assert!(
            shown.contains("formatError(r_o1.refusal as ApiBonesError"),
            "{shown}"
        );
        let shown = lines(super::calls(&ts, at(&p)).unwrap());
        assert!(
            shown.contains(
                "taken(async () => { await sdk.loadErrorCatalog(\"fr\"); return sdk.formatError(r_o1.refusal, \"fr\"); })"
            ),
            "{shown}"
        );
        let load = planned(
            Op::CatalogLoad {
                locale: "fr".into(),
            },
            Some(json!({"kind": "unit"})),
            &[("catalog.load", "loadErrorCatalog")],
            None,
        );
        let shown = lines(super::calls(&ts, at(&load)).unwrap());
        assert!(shown.contains("sdk.loadErrorCatalog(\"fr\")"), "{shown}");
        let shown = lines(super::calls(&kotlin, at(&load)).unwrap());
        assert!(shown.contains("taken { }"), "{shown}");
        let chunks = planned(Op::CatalogChunks { id: "o3".into() }, None, &[], None);
        let stop = super::calls(&kotlin, at(&chunks))
            .unwrap()
            .expect("a rendering");
        let Rendered::Unsupported(reason) = stop else {
            panic!("the native core imports no chunk");
        };
        assert!(reason.contains("TypeScript target only"), "{reason}");
        assert!(!reason.contains("hook"), "{reason}");
        let shown = lines(super::calls(&ts, at(&chunks)).unwrap());
        assert!(
            shown.contains("taken(() => SdkCallKit.catalogChunks())"),
            "{shown}"
        );
        assert!(shown.contains("Projector.static(v)"), "{shown}");
    }

    #[test]
    fn a_locale_not_loaded_is_a_format_refusal_only_where_the_members_file_locks_its_type() {
        let refused = |rows: &[(&str, &str)]| {
            let suite = suite_of(vec![planned(
                Op::ExpectStatic {
                    of: "o1".into(),
                    eq: json!(null),
                },
                None,
                rows,
                None,
            )]);
            super::Globals::of(&suite)
                .classes()
                .into_iter()
                .map(|(m, c)| (m.to_owned(), c))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            refused(&[
                ("error.call", "CallError"),
                ("catalog.not_loaded", "FormatErrorOptionError"),
            ]),
            [
                ("CallError".to_owned(), "call"),
                ("FormatErrorOptionError".to_owned(), "format"),
            ]
        );
        assert_eq!(
            refused(&[("error.call", "CallError")]),
            [("CallError".to_owned(), "call")]
        );
    }

    #[test]
    fn a_spawned_catalog_load_is_the_load_of_the_syntax_and_its_row_is_required() {
        use super::super::ts::TypeScript;
        use api_bones_sdk_model::Model;

        let ts = TypeScript::new(Model::default(), "MIT".to_owned());
        let load = Op::CatalogLoad {
            locale: "de".into(),
        };
        let spawn = |rows: &[(&str, &str)]| {
            planned(
                Op::Spawn {
                    id: "o4".into(),
                    run: Box::new(load.clone()),
                },
                Some(json!({"kind": "unit"})),
                rows,
                None,
            )
        };
        let p = spawn(&[
            ("idiom.spawn", "promise"),
            ("catalog.load", "loadErrorCatalog"),
        ]);
        let shown = text(super::calls(&ts, at(&p)).map(Option::unwrap));
        assert!(
            shown.contains("const r_o9 = taken(() => sdk.loadErrorCatalog(\"de\"));"),
            "{shown}"
        );
        let p = spawn(&[("idiom.spawn", "promise")]);
        assert!(super::calls(&ts, at(&p)).is_err());
    }

    #[test]
    fn an_op_without_an_id_binds_its_outcome_to_a_name_of_its_position() {
        let mut load = planned(
            Op::CatalogLoad {
                locale: "fr".into(),
            },
            None,
            &[],
            None,
        );
        load.index = 4;
        assert_eq!(super::binding(&load).unwrap(), "r_4");
        let chunks = planned(Op::CatalogChunks { id: "o3".into() }, None, &[], None);
        assert_eq!(super::binding(&chunks).unwrap(), "r_o3");
    }

    #[test]
    fn an_op_whose_id_names_nothing_binds_no_name_and_is_refused() {
        let chunks = planned(Op::CatalogChunks { id: String::new() }, None, &[], None);
        let refused = super::binding(&chunks).expect_err("an empty id is no name");
        assert!(format!("{refused:#}").contains("empty id"), "{refused:#}");
    }

    fn render(id: &str, golden: Option<Value>) -> Planned {
        let mut p = planned(
            Op::CatalogRender {
                id: id.into(),
                of: "o1".into(),
                locale: "de".into(),
                time_zone: None,
            },
            golden,
            &[("catalog.render", "formatError")],
            None,
        );
        p.recorded = false;
        p
    }

    fn refusal_expected_of(id: &str) -> Planned {
        planned(
            Op::ExpectError {
                of: id.into(),
                check: api_bones_sdk_testkit::program::ErrorExpect::default(),
            },
            None,
            &[],
            None,
        )
    }

    #[test]
    fn a_scenario_judging_a_render_it_names_refused_is_guarded_though_the_render_has_no_golden() {
        use super::super::suite::Scenario;
        use super::super::ts::TypeScript;
        use api_bones_sdk_model::Model;

        let ts = TypeScript::new(Model::default(), "MIT".to_owned());
        let formatted_in_french =
            open(json!({"kind": "refused", "refusal": {"formatted": {"en": {}, "fr": {}}}}));
        let scenario = |ops: Vec<Planned>| suite_of(ops).features[0].scenarios[0].clone();

        let guarded = scenario(vec![
            formatted_in_french.clone(),
            render("o2", None),
            refusal_expected_of("o2"),
        ]);
        let error = super::scenario_test(&ts, &guarded).unwrap_err().to_string();
        assert!(error.contains("judges which locales are loaded"), "{error}");
        assert!(error.contains("`fr`"), "{error}");

        let passes_guard = |scenario: &Scenario| {
            super::scenario_test(&ts, scenario)
                .err()
                .is_none_or(|error| !error.to_string().contains("judges which locales"))
        };
        let unjudged = scenario(vec![formatted_in_french.clone(), render("o2", None)]);
        assert!(passes_guard(&unjudged));

        let elsewhere = scenario(vec![
            formatted_in_french,
            render("o2", None),
            refusal_expected_of("o3"),
        ]);
        assert!(passes_guard(&elsewhere));
    }

    #[test]
    fn an_unrecorded_op_has_a_null_golden_and_no_recorded_locales() {
        use super::super::ts::TypeScript;

        let synthesized =
            json!({"kind": "refused", "refusal": {"formatted": {"en": {}, "fr": {}}}});
        let mut p = open(synthesized.clone());
        assert_eq!(super::recorded_locales(&p).len(), 2);
        assert_ne!(TypeScript::golden_text(&p), "null");
        p.recorded = false;
        assert_eq!(TypeScript::golden_text(&p), "null");
        assert!(super::recorded_locales(&p).is_empty());
        let mut bare = planned(Op::Wait { ms: 1 }, None, &[], None);
        bare.recorded = false;
        assert_eq!(TypeScript::golden_text(&bare), "null");
    }

    #[test]
    fn the_members_of_an_op_are_formatted_in_their_own_locales_only_when_they_differ() {
        let member = |locales: &[&str]| {
            let formatted: serde_json::Map<String, Value> = locales
                .iter()
                .map(|locale| ((*locale).to_owned(), json!({})))
                .collect();
            json!({"kind": "refused", "refusal": {"formatted": formatted}})
        };
        let values = |members: Vec<Value>| {
            planned(
                Op::Wait { ms: 1 },
                Some(json!({"kind": "values", "of": members})),
                &[],
                None,
            )
        };
        let same = values(vec![member(&["en", "fr"]), member(&["en", "fr"])]);
        assert_eq!(super::member_locales(&same), None);
        let found = values(vec![
            json!({"kind": "value"}),
            member(&["en"]),
            member(&["en"]),
        ]);
        assert_eq!(super::member_locales(&found), None);
        let differing = values(vec![member(&["en"]), member(&["en", "fr"]), member(&[])]);
        let each = super::member_locales(&differing).expect("differing members");
        assert_eq!(each.len(), 3);
        assert_eq!(each[0].iter().collect::<Vec<_>>(), ["en"]);
        assert_eq!(each[1].iter().collect::<Vec<_>>(), ["en", "fr"]);
        assert!(each[2].is_empty());
        let mut unrecorded = differing.clone();
        unrecorded.recorded = false;
        assert_eq!(super::member_locales(&unrecorded), None);
        assert_eq!(
            super::member_locales(&planned(Op::Wait { ms: 1 }, None, &[], None)),
            None
        );
        assert_eq!(
            super::member_locales(&planned(
                Op::Wait { ms: 1 },
                Some(json!({"kind": "value"})),
                &[],
                None
            )),
            None
        );
    }
}

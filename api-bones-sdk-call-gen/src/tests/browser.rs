// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The emitter of `tests typescript` for the browser lane.
//!
//! The suite of the browser lane is the bundle entry `generated/entry.ts`, the
//! scenarios it imports from `generated/scenarios.ts` and the Cucumber
//! bindings `generated/steps.ts`. A scenario is one async function of
//! `scenarios.ts`: it states each op with the rows the members file gives it
//! and makes the call of the SDK in place, so that the call is read where it
//! is made. The entry holds the runner that executes the scenarios in the
//! pages of a headless Chromium. The lane host
//! (`tests/sdk-browser/typescript/support`) owns what only a host can do (tabs,
//! reloads, freezing, the origins and what they served); the entry owns what
//! only a page can do (opening SDKs, reading the page's own stores) and the
//! fixture's control plane, which it reaches on the page origin.
//!
//! Every native member a scenario calls comes from the op's [`Planned::rows`].
//! Where the members file gives an op no row of its own (the open of the SDK
//! and the session client carry none), the scenario names the member of the
//! sdk-call surface here, in one place.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context as _, bail};
use api_bones_sdk_model::Model;
use api_bones_sdk_testkit::program::Op;
use serde_json::{Value, json};

use super::emit::Invocation;
use super::suite::{Emitter, Generated, Planned, Suite, camel, fill};

/// The file the lane bundles, under the generated directory.
const ENTRY_PATH: &str = "entry.ts";

/// The file that holds the scenarios, beside the entry that imports it.
const SCENARIOS_PATH: &str = "scenarios.ts";

/// The member that opens an SDK when the op carries no `open` row.
const OPEN: &str = "apiBonesSdk";

/// The member of the session that names the host I/O when the op carries no
/// `browser.host_io` row.
const HOST_IO: &str = "hostIo";

/// The member of the SDK that gives the session client, which no row names.
const SESSION_CLIENT: &str = "sessionClient";

/// The scenarios: one function each, run by the entry through the context it
/// hands them.
const SCENARIOS: &str = r#"@HEADER@import * as sdk from "@brefwiz/api-bones-test-service-sdk";

export type Obj = Record<string, any>;
/** The call of an op: the open of an SDK takes the session and the options, any other call takes nothing. */
export type Call = (...args: any[]) => Promise<any>;

/** What the entry gives a scenario. */
export interface Ctx {
  /** The SDK the op `id` opened in this page. */
  held(id: string): Obj;
  /** Runs the op `at` of the scenario with its data and the call it makes. */
  op(at: number, step: Obj, call?: Call): Promise<void>;
}

export const SCENARIOS: Record<string, (ctx: Ctx) => Promise<void>> = {
@SCENARIOS@};
"#;

/// The entry: the runner that executes the scenarios.
const ENTRY: &str = r#"@HEADER@import { type Call, type Ctx, type Obj, SCENARIOS } from "./scenarios";

type Lane = Record<string, (...args: any[]) => Promise<any>>;
type Outcome = { ok: unknown } | { refused: Obj };

/** What a scenario carries across the reload of the page that runs it. */
interface Run {
  id: string;
  next: number;
  token: string;
  session: string | null;
  tab: string;
  mark: number;
  values: Record<string, Outcome>;
  judged: string[];
}

const PROGRAM_SHA256 = "@PROGRAM_SHA256@";

/** The tab the lane host opens for a scenario, and the page that runs it. */
const FIRST_TAB = "A";
/** The key the run is kept under in the tab store of the page that runs it. */
const RESUME_KEY = "sdk-browser-lane/run";
/** The paths of the fixture's control plane: no request of the SDK. */
const CONTROL = new Set(["/scenario", "/op", "/scenario/end"]);
/** The headers that identify a caller. */
const CALLER_HEADERS = ["cookie", "authorization", "x-csrf-token"];
/** The platform code of a refusal as unauthenticated. */
const UNAUTHENTICATED = "UNAUTHORIZED";
/** The prefix of every key the SDK stores in the browser. */
const STORED_PREFIX = "brefwiz.api-bones/v1/";
const WAIT_MS = 5000;
const SETTLE_MS = 250;

const page = window as unknown as Obj;
page.__sdkBrowserNotices = 0;
const held = new Map<string, Obj>();

const sleep = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));

function must(condition: boolean, text: string): asserts condition {
  if (!condition) throw new Error(text);
}

/** The SDK the op `id` opened in this page. */
function heldBy(id: string): Obj {
  const handle = held.get(id);
  must(handle !== undefined, `no SDK ${id} is open in this page`);
  return handle;
}

/** The commands of the lane host, from a page that was not handed them. */
function laneOf(): Lane {
  return new Proxy({}, { get: (_target, command: string) => (...args: any[]) => page.__lane(command, ...args) }) as Lane;
}

/** A store the caller passes in place of the browser's. */
function memoryStore(): Obj {
  const entries = new Map<string, string>();
  return {
    getItem: (key: string) => (entries.has(key) ? entries.get(key) : null),
    setItem: (key: string, value: string) => void entries.set(key, value),
    removeItem: (key: string) => void entries.delete(key),
  };
}

/** A value of the SDK as plain data. */
function plain(value: unknown): unknown {
  if (value === undefined || value === null) return null;
  return JSON.parse(JSON.stringify(value, (_key, item) => (typeof item === "bigint" ? item.toString() : item)));
}

function refusal(error: any): Obj {
  return {
    code: error?.code,
    platform: error?.platform,
    connectCode: error?.connectCode,
    emitter: error?.emitter,
    message: String(error?.message ?? error),
  };
}

/** The address an SDK is opened at; none leaves the choice to the SDK. */
async function baseOf(base: string, lane: Lane): Promise<string | null> {
  const origins = await lane.origins();
  switch (base) {
    case "none":
      return null;
    case "page":
      return origins.page;
    case "second":
      return origins.second;
    case "public":
      return `${origins.page}/public`;
    default:
      throw new Error(`no base address ${base}`);
  }
}

/** Runs one SDK op in this page through the call the scenario made of it; a refusal of the SDK is the outcome, anything else is thrown. */
async function perform(step: Obj, call: Call | undefined, lane: Lane): Promise<Outcome> {
  const op = step.op;
  must(call !== undefined, `the browser lane runs no op ${op.op}`);
  if (op.op === "browser.open") {
    const session: Obj = { credential: "anonymous", onUnauthenticated: () => void (page.__sdkBrowserNotices += 1) };
    if (op.in_memory_store) session[step.open.host_io] = { durableStore: memoryStore() };
    const base = await baseOf(op.base, lane);
    try {
      held.set(op.id, await call(session, base === null ? undefined : { baseUrl: base }));
      return { ok: null };
    } catch (error) {
      return { refused: refusal(error) };
    }
  }
  heldBy(op.sdk);
  try {
    return { ok: plain(await call()) };
  } catch (error) {
    return { refused: refusal(error) };
  }
}

/** The keys of the SDK this page's localStorage holds. */
function storedKeys(): string[] {
  const keys: string[] = [];
  try {
    for (let at = 0; at < localStorage.length; at += 1) {
      const key = localStorage.key(at);
      if (key !== null && key.startsWith(STORED_PREFIX)) keys.push(key);
    }
  } catch {
    // A page whose storage is refused holds no key.
  }
  return keys;
}

/** The outcome of the op `target` of the scenario `slug`, made in this page; no other op runs. */
async function exec(slug: string, target: number): Promise<Outcome> {
  const scenario = SCENARIOS[slug];
  must(scenario !== undefined, `no scenario ${slug}`);
  const lane = laneOf();
  const made: { outcome?: Outcome } = {};
  await scenario({
    held: heldBy,
    op: async (at, step, call) => {
      if (at === target) made.outcome = await perform(step, call, lane);
    },
  });
  must(made.outcome !== undefined, `scenario ${slug} has no op ${target}`);
  return made.outcome;
}

/** One command of the lane host, run in the page of the tab it names. */
async function tab(name: string, op: string, args: Obj): Promise<unknown> {
  switch (op) {
    case "exec":
      return exec(args.slug, args.at);
    case "notices":
      return page.__sdkBrowserNotices;
    case "stored":
      return storedKeys();
    default:
      throw new Error(`tab ${name}: no command ${op}`);
  }
}

/** A command in the page of `name`: this one when it is the page that runs the scenario. */
function inTab(name: string, op: string, args: Obj, lane: Lane): Promise<any> {
  return name === FIRST_TAB ? tab(name, op, args) : lane.onTab(name, op, args);
}

/** The fixture's control plane, on the page origin. */
async function post(path: string, body: Obj): Promise<Obj> {
  const response = await fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  return (await response.json()) as Obj;
}

/** What an origin served for the SDK since the scenario began. */
async function requests(lane: Lane, which: string): Promise<{ path: string; headers: Obj }[]> {
  return (await lane.seen(which)).filter((request: Obj) => !CONTROL.has(request.path));
}

async function notices(tabName: string, lane: Lane): Promise<number> {
  return (await inTab(tabName, "notices", {}, lane)) as number;
}

/** The notices of a tab once its signals settled: reached `times`, and no more come. */
async function noticesOf(tabName: string, times: number, lane: Lane): Promise<void> {
  const deadline = Date.now() + WAIT_MS;
  while ((await notices(tabName, lane)) < times && Date.now() < deadline) await sleep(50);
  await sleep(SETTLE_MS);
  const got = await notices(tabName, lane);
  must(got === times, `the unauthenticated notice of tab ${tabName} ran ${got} time(s), not ${times}`);
}

async function judge(claim: Obj, run: Run, lane: Lane): Promise<void> {
  switch (claim.claim) {
    case "served": {
      const served = (await requests(lane, claim.origin)).length;
      must(served === claim.count, `the ${claim.origin} origin served ${served} request(s), not ${claim.count}`);
      return;
    }
    case "latest_header": {
      const latest = (await requests(lane, "page")).at(-1);
      must(latest !== undefined, "the page origin served no request");
      const present = latest.headers[String(claim.name).toLowerCase()] !== undefined;
      must(present === claim.present, `the latest request ${present ? "carried" : "lacked"} the ${claim.name} header`);
      return;
    }
    case "latest_anonymous": {
      const latest = (await requests(lane, "page")).at(-1);
      must(latest !== undefined, "the page origin served no request");
      const carried = CALLER_HEADERS.filter((name) => latest.headers[name] !== undefined);
      must(carried.length === 0, `the latest request carried ${carried.join(", ")}`);
      return;
    }
    case "same_session": {
      const answer = run.values[claim.of] as Obj;
      const opened = run.values[claim.opened] as Obj;
      must(answer !== undefined && "ok" in answer && opened !== undefined && "ok" in opened, "the session was not opened and asked for");
      must(answer.ok === opened.ok && answer.ok !== "", `the answer ${JSON.stringify(answer.ok)} is not the session ${JSON.stringify(opened.ok)}`);
      return;
    }
    case "no_stored_key": {
      const keys = (await inTab(run.tab, "stored", {}, lane)) as string[];
      must(keys.length === 0, `localStorage holds ${keys.join(", ")}`);
      return;
    }
    case "notices":
      return noticesOf(claim.tab, claim.times, lane);
    case "no_old_csrf": {
      const old = `csrf-${run.session}`;
      const sent = (await requests(lane, "page")).slice(run.mark).filter((request) => request.headers["x-csrf-token"] === old);
      must(sent.length === 0, `tab ${claim.tab} sent the CSRF token of the old session`);
      return;
    }
    default:
      throw new Error(`no claim ${claim.claim}`);
  }
}

/** The outcome an op id names. */
function outcomeOf(run: Run, id: string): Outcome {
  const outcome = run.values[id];
  must(outcome !== undefined, `no outcome ${id}`);
  return outcome;
}

const REFUSAL_CHECKS: Record<string, string> = { code: "code", platform: "platform", emitter: "emitter", connect: "connectCode" };

function judgeRefusal(outcome: Outcome, check: Obj): void {
  must("refused" in outcome, "the call was not refused");
  for (const key of Object.keys(check)) {
    if (key === "op" || key === "of" || key === "unauthenticated" || key in REFUSAL_CHECKS) continue;
    throw new Error(`the browser lane does not judge a refusal's ${key}`);
  }
  const refused = outcome.refused;
  if (check.unauthenticated === true) must(refused.platform === UNAUTHENTICATED, `the refusal is ${refused.platform}, not unauthenticated`);
  for (const [field, member] of Object.entries(REFUSAL_CHECKS)) {
    if (check[field] !== undefined) must(refused[member] === check[field], `the refusal's ${field} is ${refused[member]}, not ${check[field]}`);
  }
}

async function action(run: Run, op: Obj, lane: Lane): Promise<void> {
  switch (op.action) {
    case "open":
      // The lane host opened the first tab with the page.
      if (op.tab !== FIRST_TAB) await lane.openTab(op.tab);
      return;
    case "reload":
      await lane.reload(op.tab);
      if (op.tab === FIRST_TAB) {
        // The page that runs the scenario is gone; the lane host runs it again and it resumes.
        await sleep(WAIT_MS);
        throw new Error("the page did not reload");
      }
      return;
    case "freeze":
      return lane.freeze(op.tab);
    case "activate":
      return lane.activate(op.tab);
    default:
      throw new Error(`no tab action ${op.action}`);
  }
}

async function execute(run: Run, step: Obj, at: number, call: Call | undefined, lane: Lane): Promise<void> {
  const op = step.op;
  switch (op.op) {
    case "host.anonymous":
      return;
    case "fixture": {
      const body = op.json.op === "revoke_session" ? { ...op.json, session: run.session } : op.json;
      const answer = await post("/op", { token: run.token, op: body });
      must(answer.ok === true, String(answer.text ?? "the fixture refused an op"));
      return;
    }
    case "browser.tab":
      return action(run, op, lane);
    case "browser.in":
      run.tab = op.tab;
      return;
    case "browser.expect":
      return judge(op.claim, run, lane);
    case "expect.static": {
      const outcome = outcomeOf(run, op.of);
      must("ok" in outcome && JSON.stringify(outcome.ok) === JSON.stringify(op.eq), `the outcome ${op.of} is ${JSON.stringify(outcome)}, not ${JSON.stringify(op.eq)}`);
      return;
    }
    case "expect.value": {
      const outcome = outcomeOf(run, op.of);
      must("ok" in outcome && outcome.ok !== null && typeof outcome.ok === "object", `the outcome ${op.of} is ${JSON.stringify(outcome)}, not a value`);
      for (const [field, expected] of Object.entries(op.fields as Obj)) {
        const got = (outcome.ok as Obj)[camelOf(field)];
        must(JSON.stringify(got) === JSON.stringify(expected), `the field ${field} is ${JSON.stringify(got)}, not ${JSON.stringify(expected)}`);
      }
      return;
    }
    case "expect.error":
      run.judged.push(op.of);
      judgeRefusal(outcomeOf(run, op.of), op);
      return;
    default: {
      must(call !== undefined, `the browser lane runs no op ${op.op}`);
      if (op.op === "browser.who_am_i") run.mark = (await requests(lane, "page")).length;
      const outcome: Outcome = run.tab === FIRST_TAB ? await perform(step, call, lane) : await lane.onTab(run.tab, "exec", { slug: run.id, at });
      run.values[op.id ?? `#${at}`] = outcome;
      if (op.op === "browser.open_session" && "ok" in outcome) run.session = outcome.ok as string;
    }
  }
}

function camelOf(name: string): string {
  return name.replace(/_([a-z])/g, (_match, letter: string) => letter.toUpperCase());
}

function load(id: string): Run | null {
  const text = sessionStorage.getItem(RESUME_KEY);
  const run = text === null ? null : (JSON.parse(text) as Run);
  return run !== null && run.id === id ? run : null;
}

function save(run: Run): void {
  sessionStorage.setItem(RESUME_KEY, JSON.stringify(run));
}

/** The context a scenario runs in: the ops a reload of the page already ran are skipped. */
function context(state: Run, lane: Lane): Ctx {
  return {
    held: heldBy,
    op: async (at, step, call) => {
      if (at < state.next) return;
      must(step.unsupported === undefined, `op ${at} is unsupported: ${step.unsupported}`);
      state.next = at + 1;
      save(state);
      await execute(state, step, at, call, lane);
      save(state);
    },
  };
}

/** Runs the scenario `id` in this page; after a reload of the page the lane host calls it again and it resumes. */
async function run(id: string, lane: Lane): Promise<void> {
  const scenario = SCENARIOS[id];
  must(scenario !== undefined, `no scenario ${id}`);
  let state = load(id);
  if (state === null) {
    const begun = await post("/scenario", { slug: id, program_sha256: PROGRAM_SHA256 });
    must(typeof begun.token === "string", String(begun.text ?? "the fixture opened no scenario"));
    state = { id, next: 0, token: begun.token as string, session: null, tab: FIRST_TAB, mark: 0, values: {}, judged: [] };
    save(state);
  }
  await scenario(context(state, lane));
  const unjudged = Object.keys(state.values).filter((key) => "refused" in state.values[key] && !state.judged.includes(key));
  must(unjudged.length === 0, `the refusal of ${unjudged.join(", ")} was never judged`);
  const ended = await post("/scenario/end", { token: state.token });
  must(ended.ok === true, String(ended.text ?? "the fixture closed the scenario red"));
  sessionStorage.removeItem(RESUME_KEY);
}

page.__sdkBrowser = { scenarios: Object.keys(SCENARIOS), run, tab };
"#;

/// The file the Cucumber lane imports, under the generated directory.
const STEPS_PATH: &str = "steps.ts";

/// The Cucumber bindings of the lane: one step per step text of the suite,
/// each a dispatch of the scenario a pickle names to the bundle the host
/// loaded into the page.
///
/// The world the lane supplies answers `runScenario(slug)`: it opens the
/// scenario's context and tab A, calls `window.__sdkBrowser.run(slug, lane)`
/// and survives the reloads of tab A. The scenario is one program of the
/// bundle, so the first step of a pickle runs all of it and the rest of its
/// steps only confirm that it was run.
const STEPS: &str = r#"@HEADER@import { Before, Given } from "@cucumber/cucumber";

/** What the world of the lane gives the generated steps. */
interface BrowserWorld {
  runScenario(slug: string): Promise<void>;
}

const PROGRAM_SHA256 = "@PROGRAM_SHA256@";
/** The slug of the scenario each title names. */
const SLUGS: Record<string, string> = @SLUGS@;

const slugs = new WeakMap<object, string>();
const dispatched = new WeakSet<object>();

Before(function (this: BrowserWorld, { pickle }: { pickle: { name: string } }) {
  const slug = SLUGS[pickle.name];
  if (slug === undefined) throw new Error(`the generator ${PROGRAM_SHA256} declared no scenario titled ${JSON.stringify(pickle.name)}`);
  slugs.set(this, slug);
});

/** Runs the scenario of the pickle the step `text` belongs to, once. */
async function dispatch(world: BrowserWorld, text: string): Promise<void> {
  const slug = slugs.get(world);
  if (slug === undefined) throw new Error(`no scenario is running for the step ${JSON.stringify(text)}`);
  if (dispatched.has(world)) return;
  dispatched.add(world);
  await world.runScenario(slug);
}
@BINDINGS@"#;

/// The header of the generated file of a package licensed `license`.
fn header(license: &str) -> String {
    format!(
        "// SPDX-License-Identifier: {license}\n// Generated by api-bones-sdk-gen tests typescript; do not edit.\n"
    )
}

/// The regular expression literal that matches exactly `text`.
fn regex_literal(text: &str) -> anyhow::Result<String> {
    let mut literal = String::with_capacity(text.len() + 4);
    literal.push_str("/^");
    for character in text.chars() {
        match character {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                bail!("the step text {text:?} spans lines")
            }
            '\\' | '^' | '$' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' => {
                literal.push('\\');
                literal.push(character);
            }
            _ => literal.push(character),
        }
    }
    literal.push_str("$/");
    Ok(literal)
}

/// `.name` for a member `name` that spells an identifier.
fn access(name: &str) -> anyhow::Result<String> {
    let mut characters = name.chars();
    let starts = characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || first == '$');
    if !starts || !characters.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
        bail!("`{name}` is not a member name");
    }
    Ok(format!(".{name}"))
}

/// The call of one op on the SDK its scenario holds: `() => ctx.held("o1").client.member(args)`.
fn call_source(sdk: &str, client: &str, member: &str, args: &[Value]) -> anyhow::Result<String> {
    let args = args
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    Ok(format!(
        "() => ctx.held({}){}{}({args})",
        serde_json::to_string(sdk)?,
        access(client)?,
        access(member)?
    ))
}

/// An op of a scenario: what the runner reads of it, and the call it makes.
type Statement = (Value, Option<String>);

/// The emitter of the browser lane, over the exports whose parameters give a
/// call's arguments their order.
pub(super) struct BrowserEmitter {
    model: Model,
    license: String,
}

impl BrowserEmitter {
    /// The emitter of a package licensed `license`.
    pub(super) fn new(model: Model, license: String) -> Self {
        Self { model, license }
    }

    /// One op as its scenario states it: the data the runner reads, then the
    /// call the op makes where it makes one.
    fn step(&self, p: &Planned) -> anyhow::Result<Statement> {
        let mut data = json!({ "op": serde_json::to_value(&p.op)? });
        if let Some(unsupported) = &p.unsupported {
            data["unsupported"] = json!(unsupported.reason);
            return Ok((data, None));
        }
        if let Op::BrowserOpen {
            in_memory_store, ..
        } = &p.op
        {
            if *in_memory_store {
                data["open"] = json!({ "host_io": member(p, "browser.host_io", HOST_IO) });
            }
            let call = format!(
                "(session, options) => sdk{}(session, options)",
                access(member(p, "open", OPEN))?
            );
            return Ok((data, Some(call)));
        }
        Ok((data, self.call_of(p)?))
    }

    /// The call an SDK op makes: its client, its member and its arguments.
    fn call_of(&self, p: &Planned) -> anyhow::Result<Option<String>> {
        Ok(Some(match &p.op {
            Op::Call {
                sdk,
                client,
                method,
                args,
                trace,
                ..
            } => {
                if trace.is_some() {
                    bail!("a browser scenario carries no caller trace");
                }
                let run = Invocation {
                    sdk,
                    client: *client,
                    method,
                    args,
                    trace: None,
                };
                let mut positional = Vec::new();
                let mut options = serde_json::Map::new();
                for bound in run.arguments(&self.model)? {
                    if bound.optional {
                        options.insert(camel(&bound.name), bound.value);
                    } else {
                        positional.push(bound.value);
                    }
                }
                if !options.is_empty() {
                    positional.push(Value::Object(options));
                }
                call_source(
                    sdk,
                    p.client_member(client)?,
                    p.row(&format!("call.{method}"))?,
                    &positional,
                )?
            }
            Op::HostRemember { sdk, widget, .. } => call_source(
                sdk,
                p.row("client.widgets")?,
                p.row("host.remember")?,
                &[json!(widget)],
            )?,
            Op::BrowserRecall { sdk, widget, .. } => call_source(
                sdk,
                p.row("client.widgets")?,
                p.row("browser.recall")?,
                &[json!(widget)],
            )?,
            Op::BrowserRememberDraft { sdk, text } => call_source(
                sdk,
                p.row("client.widgets")?,
                p.row("browser.remember_draft")?,
                &[json!(text)],
            )?,
            Op::BrowserDraft { sdk, .. } => {
                call_source(sdk, p.row("client.widgets")?, p.row("browser.draft")?, &[])?
            }
            Op::BrowserOpenSession { sdk, .. } => call_source(
                sdk,
                member(p, "client.session", SESSION_CLIENT),
                p.row("browser.open_session")?,
                &[],
            )?,
            Op::BrowserWhoAmI { sdk, .. } => call_source(
                sdk,
                member(p, "client.session", SESSION_CLIENT),
                p.row("browser.who_am_i")?,
                &[],
            )?,
            _ => return Ok(None),
        }))
    }

    /// The functions of the scenarios, keyed by slug.
    fn scenarios(&self, suite: &Suite) -> anyhow::Result<String> {
        let mut slugs = BTreeSet::new();
        let mut text = String::new();
        for scenario in suite.scenarios() {
            let statements = scenario
                .ops()
                .map(|p| self.step(p))
                .collect::<anyhow::Result<Vec<_>>>()
                .with_context(|| {
                    format!("scenario `{}` of `{}`", scenario.slug, scenario.feature)
                })?;
            if !slugs.insert(scenario.slug.as_str()) {
                bail!("two scenarios are named `{}`", scenario.slug);
            }
            writeln!(
                text,
                "  {}: async (ctx) => {{",
                serde_json::to_string(&scenario.slug)?
            )?;
            for (at, (data, call)) in statements.iter().enumerate() {
                let call = call
                    .as_deref()
                    .map(|source| format!(", {source}"))
                    .unwrap_or_default();
                writeln!(
                    text,
                    "    await ctx.op({at}, {}{call});",
                    serde_json::to_string(data)?
                )?;
            }
            writeln!(text, "  }},")?;
        }
        Ok(text)
    }
}

/// The member the row `key` names, or `fallback` when the op has no such row.
fn member<'a>(p: &'a Planned, key: &str, fallback: &'a str) -> &'a str {
    p.row(key).unwrap_or(fallback)
}

impl Emitter for BrowserEmitter {
    fn target(&self) -> &'static str {
        "typescript"
    }

    fn model(&self) -> Option<&Model> {
        Some(&self.model)
    }

    fn emit(&self, suite: &Suite) -> anyhow::Result<Vec<Generated>> {
        let header = header(&self.license);
        let entry = fill(
            ENTRY,
            &[
                ("HEADER", &header),
                ("PROGRAM_SHA256", &suite.program_sha256),
            ],
        )?;
        let scenarios = fill(
            SCENARIOS,
            &[("HEADER", &header), ("SCENARIOS", &self.scenarios(suite)?)],
        )?;
        Ok(vec![
            Generated {
                path: PathBuf::from(ENTRY_PATH),
                text: entry,
            },
            Generated {
                path: PathBuf::from(STEPS_PATH),
                text: self.steps(suite)?,
            },
            Generated {
                path: PathBuf::from(SCENARIOS_PATH),
                text: scenarios,
            },
        ])
    }
}

impl BrowserEmitter {
    /// The Cucumber bindings: each title to its slug, and one step for every
    /// step text of the suite.
    fn steps(&self, suite: &Suite) -> anyhow::Result<String> {
        let mut slugs = BTreeMap::new();
        let mut texts = BTreeSet::new();
        for scenario in suite.scenarios() {
            if slugs
                .insert(scenario.title.as_str(), scenario.slug.as_str())
                .is_some()
            {
                bail!("two scenarios are titled `{}`", scenario.title);
            }
            texts.extend(scenario.steps.iter().map(|step| step.text.as_str()));
        }
        let mut bindings = String::new();
        for text in texts {
            write!(
                bindings,
                "\nGiven({}, async function (this: BrowserWorld) {{\n  await dispatch(this, {});\n}});\n",
                regex_literal(text)?,
                serde_json::to_string(text)?
            )?;
        }
        fill(
            STEPS,
            &[
                ("HEADER", &header(&self.license)),
                ("PROGRAM_SHA256", &suite.program_sha256),
                ("SLUGS", &serde_json::to_string_pretty(&slugs)?),
                ("BINDINGS", &bindings),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use api_bones_sdk_testkit::program::BrowserBase;

    use super::super::emit::testing::planned;
    use super::super::members::Unsupported;
    use super::super::suite::{Feature, Scenario, Step};
    use super::*;

    fn emitter() -> BrowserEmitter {
        BrowserEmitter::new(Model::default(), "MIT".to_owned())
    }

    /// The model of the test service, whose `WidgetsClient::get_widget` orders
    /// the arguments of a call.
    fn service() -> BrowserEmitter {
        let model = api_bones_sdk_gen::features::read_model(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/l2"),
        )
        .expect("the model of the test service");
        BrowserEmitter::new(model, "MIT".to_owned())
    }

    fn suite_of(slug: &str, ops: Vec<Planned>) -> Suite {
        Suite {
            program_sha256: "p".repeat(64),
            golden_set_sha256: "g".repeat(64),
            features: vec![Feature {
                name: "sdk_browser_host".into(),
                scenarios: vec![Scenario {
                    feature: "sdk_browser_host".into(),
                    slug: slug.into(),
                    title: "A title".into(),
                    canary: None,
                    steps: vec![Step {
                        index: 0,
                        text: "a step".into(),
                        ops: ops
                            .into_iter()
                            .enumerate()
                            .map(|(index, mut p)| {
                                p.index = index;
                                p
                            })
                            .collect(),
                    }],
                }],
            }],
            scope: BTreeMap::new(),
        }
    }

    fn op(json: Value) -> Op {
        super::super::emit::testing::op(json)
    }

    fn statement(emitter: &BrowserEmitter, op: Op, rows: &[(&str, &str)]) -> Statement {
        emitter
            .step(&planned(op, None, rows, None))
            .expect("a statement")
    }

    fn call(emitter: &BrowserEmitter, op: Op, rows: &[(&str, &str)]) -> String {
        statement(emitter, op, rows).1.expect("a call")
    }

    fn widget_call() -> Op {
        op(json!({
            "op": "call", "id": "o2", "sdk": "o1", "client": "widgets",
            "method": "get_widget", "args": {"id": "w1"}
        }))
    }

    const CALL_ROWS: [(&str, &str); 3] = [
        ("idiom.unary", "UNARY"),
        ("client.widgets", "widgetsClient"),
        ("call.get_widget", "getWidget"),
    ];

    #[test]
    fn the_emitter_is_the_typescript_target() {
        assert_eq!(emitter().target(), "typescript");
    }

    #[test]
    fn the_suite_is_an_entry_scenarios_and_steps_that_name_their_license_program_and_scenarios() {
        let suite = suite_of("a_slug", vec![planned(Op::HostAnonymous, None, &[], None)]);
        let files = emitter().emit(&suite).expect("an entry");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, PathBuf::from("entry.ts"));
        assert_eq!(files[1].path, PathBuf::from("steps.ts"));
        assert_eq!(files[2].path, PathBuf::from("scenarios.ts"));
        let text = &files[0].text;
        assert!(
            text.starts_with("// SPDX-License-Identifier: MIT\n"),
            "{text}"
        );
        assert!(text.contains(&"p".repeat(64)));
        assert!(text.contains("SCENARIOS } from \"./scenarios\";"));
        let scenarios = &files[2].text;
        assert!(
            scenarios.starts_with("// SPDX-License-Identifier: MIT\n"),
            "{scenarios}"
        );
        assert!(scenarios.contains("from \"@brefwiz/api-bones-test-service-sdk\""));
        assert!(
            scenarios.contains("  \"a_slug\": async (ctx) => {\n"),
            "{scenarios}"
        );
        assert!(
            scenarios.contains("    await ctx.op(0, {\"op\":{\"op\":\"host.anonymous\"}});\n"),
            "{scenarios}"
        );
        for file in &files {
            for placeholder in ["@HEADER@", "@PROGRAM_SHA256@", "@SCENARIOS@", "@BINDINGS@"] {
                assert!(
                    !file.text.contains(placeholder),
                    "an unfilled {placeholder}"
                );
            }
        }
    }

    #[test]
    fn the_entry_exposes_the_scenarios_run_and_tab_to_the_lane_host() {
        let text = emitter()
            .emit(&suite_of(
                "a_slug",
                vec![planned(Op::HostAnonymous, None, &[], None)],
            ))
            .expect("an entry")
            .remove(0)
            .text;
        assert!(
            text.contains("page.__sdkBrowser = { scenarios: Object.keys(SCENARIOS), run, tab }")
        );
        assert!(text.contains("sessionStorage"));
        assert!(text.contains("lane.onTab(run.tab, \"exec\", { slug: run.id, at })"));
    }

    #[test]
    fn a_scenario_states_its_ops_in_order_with_the_call_each_makes() {
        let suite = suite_of(
            "a_slug",
            vec![
                planned(open_op(false), None, &[], None),
                planned(widget_call(), None, &CALL_ROWS, None),
                planned(Op::BrowserIn { tab: "B".into() }, None, &[], None),
            ],
        );
        let scenarios = service().emit(&suite).expect("scenarios").remove(2).text;
        let at = |needle: &str| {
            scenarios
                .find(needle)
                .unwrap_or_else(|| panic!("{needle}: {scenarios}"))
        };
        let open = at("await ctx.op(0, ");
        let widget = at("await ctx.op(1, ");
        let tab = at("await ctx.op(2, ");
        assert!(open < widget && widget < tab);
        assert!(scenarios.contains("(session, options) => sdk.apiBonesSdk(session, options));"));
        assert!(scenarios.contains(", () => ctx.held(\"o1\").widgetsClient.getWidget(\"w1\"));"));
        assert!(scenarios.contains("\"op\":\"browser.in\""));
    }

    #[test]
    fn the_steps_bind_each_title_to_its_slug_and_each_step_text_once_as_a_literal() {
        let mut suite = suite_of("a_slug", vec![planned(Op::HostAnonymous, None, &[], None)]);
        let mut second = suite.features[0].scenarios[0].clone();
        second.slug = "b_slug".into();
        second.title = "B title".into();
        suite.features[0].scenarios.push(second);
        let files = emitter().emit(&suite).expect("an entry and steps");
        let text = &files[1].text;
        assert!(
            text.starts_with("// SPDX-License-Identifier: MIT\n"),
            "{text}"
        );
        assert!(text.contains("\"A title\": \"a_slug\""), "{text}");
        assert!(text.contains("\"B title\": \"b_slug\""), "{text}");
        assert_eq!(text.matches("\"a step\"").count(), 1, "{text}");
        assert_eq!(text.matches("Given(/^a step$/, ").count(), 1, "{text}");
        assert!(!text.contains("new RegExp"), "{text}");
        assert!(text.contains("world.runScenario(slug)"));
        assert!(text.contains(&"p".repeat(64)));
    }

    #[test]
    fn a_step_text_is_matched_whole_and_as_written() {
        assert_eq!(
            regex_literal("a (b) [c] {d} e.f* g+h? i|j ^k$ l/m \\n").expect("a literal"),
            r"/^a \(b\) \[c\] \{d\} e\.f\* g\+h\? i\|j \^k\$ l\/m \\n$/"
        );
        let error = regex_literal("two\nlines").unwrap_err();
        assert!(error.to_string().contains("spans lines"), "{error}");
    }

    #[test]
    fn a_member_that_is_no_identifier_is_refused() {
        assert_eq!(access("getWidget").expect("an access"), ".getWidget");
        assert_eq!(access("$a_1").expect("an access"), ".$a_1");
        for name in ["", "1a", "a-b", "a b"] {
            assert!(access(name).is_err(), "{name}");
        }
    }

    #[test]
    fn two_scenarios_of_one_title_are_refused() {
        let mut suite = suite_of("a_slug", vec![planned(Op::HostAnonymous, None, &[], None)]);
        let mut again = suite.features[0].scenarios[0].clone();
        again.slug = "b_slug".into();
        suite.features[0].scenarios.push(again);
        let error = emitter().emit(&suite).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("two scenarios are titled `A title`"),
            "{error}"
        );
    }

    #[test]
    fn two_scenarios_of_one_slug_are_refused() {
        let mut suite = suite_of("a_slug", vec![planned(Op::HostAnonymous, None, &[], None)]);
        let again = suite.features[0].scenarios[0].clone();
        suite.features[0].scenarios.push(again);
        let error = emitter().emit(&suite).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("two scenarios are named `a_slug`"),
            "{error}"
        );
    }

    #[test]
    fn a_scenario_whose_op_cannot_be_read_names_the_scenario() {
        let suite = suite_of("a_slug", vec![planned(widget_call(), None, &[], None)]);
        let error = emitter().emit(&suite).unwrap_err();
        assert!(
            format!("{error:#}").contains("scenario `a_slug` of `sdk_browser_host`"),
            "{error:#}"
        );
    }

    #[test]
    fn an_op_the_target_cannot_render_carries_its_reason_and_no_call() {
        let mut p = planned(widget_call(), None, &CALL_ROWS, None);
        p.unsupported = Some(Unsupported {
            row: "call.get_widget".into(),
            reason: "no row".into(),
        });
        let (data, call) = emitter().step(&p).expect("a statement");
        assert_eq!(data["unsupported"], "no row");
        assert!(call.is_none());
    }

    #[test]
    fn an_op_with_no_member_is_only_the_op() {
        let statement = statement(&emitter(), Op::BrowserIn { tab: "B".into() }, &[]);
        assert_eq!(
            statement,
            (json!({"op": {"op": "browser.in", "tab": "B"}}), None)
        );
    }

    #[test]
    fn a_call_gives_the_client_and_member_the_rows_name_and_the_ordered_arguments() {
        assert_eq!(
            call(&service(), widget_call(), &CALL_ROWS),
            "() => ctx.held(\"o1\").widgetsClient.getWidget(\"w1\")"
        );
    }

    #[test]
    fn a_call_the_model_does_not_know_is_an_error() {
        let error = emitter()
            .step(&planned(widget_call(), None, &CALL_ROWS, None))
            .unwrap_err();
        assert!(
            error.to_string().contains("the model has no export"),
            "{error}"
        );
    }

    #[test]
    fn a_call_with_a_caller_trace_is_an_error() {
        let traced = op(json!({
            "op": "call", "id": "o2", "sdk": "o1", "client": "widgets",
            "method": "get_widget", "args": {"id": "w1"},
            "trace": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
        }));
        let error = service()
            .step(&planned(traced, None, &CALL_ROWS, None))
            .unwrap_err();
        assert!(error.to_string().contains("no caller trace"), "{error}");
    }

    #[test]
    fn a_call_without_its_member_row_is_an_error() {
        assert!(
            service()
                .step(&planned(widget_call(), None, &CALL_ROWS[..2], None))
                .is_err()
        );
    }

    #[test]
    fn a_call_member_that_is_no_identifier_is_an_error() {
        let rows = [
            ("client.widgets", "widgets-client"),
            ("call.get_widget", "getWidget"),
        ];
        let error = service()
            .step(&planned(widget_call(), None, &rows, None))
            .unwrap_err();
        assert!(
            error.to_string().contains("is not a member name"),
            "{error}"
        );
    }

    #[test]
    fn the_store_exports_are_calls_of_the_widgets_client() {
        let rows = |facet: &'static str, member: &'static str| {
            vec![("client.widgets", "widgetsClient"), (facet, member)]
        };
        assert_eq!(
            call(
                &emitter(),
                Op::HostRemember {
                    id: "o2".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
                &rows("host.remember", "rememberWidget"),
            ),
            "() => ctx.held(\"o1\").widgetsClient.rememberWidget(\"w1\")"
        );
        assert_eq!(
            call(
                &emitter(),
                Op::BrowserRecall {
                    id: "o3".into(),
                    sdk: "o1".into(),
                    widget: "w1".into(),
                },
                &rows("browser.recall", "recalledWidgetName"),
            ),
            "() => ctx.held(\"o1\").widgetsClient.recalledWidgetName(\"w1\")"
        );
        assert_eq!(
            call(
                &emitter(),
                Op::BrowserRememberDraft {
                    sdk: "o1".into(),
                    text: "hello".into(),
                },
                &rows("browser.remember_draft", "rememberDraft"),
            ),
            "() => ctx.held(\"o1\").widgetsClient.rememberDraft(\"hello\")"
        );
        assert_eq!(
            call(
                &emitter(),
                Op::BrowserDraft {
                    id: "o4".into(),
                    sdk: "o1".into(),
                },
                &rows("browser.draft", "draft"),
            ),
            "() => ctx.held(\"o1\").widgetsClient.draft()"
        );
    }

    #[test]
    fn a_store_export_without_its_widgets_client_row_is_an_error() {
        let op = Op::BrowserDraft {
            id: "o4".into(),
            sdk: "o1".into(),
        };
        assert!(
            emitter()
                .step(&planned(op, None, &[("browser.draft", "draft")], None))
                .is_err()
        );
    }

    #[test]
    fn the_session_exports_are_calls_of_the_session_client_the_rows_do_not_name() {
        assert_eq!(
            call(
                &emitter(),
                Op::BrowserOpenSession {
                    id: "o2".into(),
                    sdk: "o1".into(),
                },
                &[("browser.open_session", "openSession")],
            ),
            "() => ctx.held(\"o1\").sessionClient.openSession()"
        );
        assert_eq!(
            call(
                &emitter(),
                Op::BrowserWhoAmI {
                    id: "o3".into(),
                    sdk: "o1".into(),
                },
                &[("browser.who_am_i", "whoAmI")],
            ),
            "() => ctx.held(\"o1\").sessionClient.whoAmI()"
        );
    }

    #[test]
    fn a_session_client_row_replaces_the_default() {
        let who = call(
            &emitter(),
            Op::BrowserWhoAmI {
                id: "o3".into(),
                sdk: "o1".into(),
            },
            &[
                ("browser.who_am_i", "whoAmI"),
                ("client.session", "sessions"),
            ],
        );
        assert_eq!(who, "() => ctx.held(\"o1\").sessions.whoAmI()");
    }

    #[test]
    fn a_session_export_without_its_row_is_an_error() {
        let op = Op::BrowserWhoAmI {
            id: "o3".into(),
            sdk: "o1".into(),
        };
        assert!(emitter().step(&planned(op, None, &[], None)).is_err());
    }

    fn open_op(in_memory_store: bool) -> Op {
        Op::BrowserOpen {
            id: "o1".into(),
            tab: "A".into(),
            base: BrowserBase::Page,
            in_memory_store,
        }
    }

    #[test]
    fn an_open_with_no_row_opens_through_the_sdk_member_of_the_surface() {
        let (data, call) = statement(&emitter(), open_op(false), &[]);
        assert_eq!(
            call.as_deref(),
            Some("(session, options) => sdk.apiBonesSdk(session, options)")
        );
        assert!(data.get("open").is_none());
    }

    #[test]
    fn an_open_row_names_the_member_that_opens() {
        let call = call(&emitter(), open_op(false), &[("open", "openSdk")]);
        assert_eq!(call, "(session, options) => sdk.openSdk(session, options)");
    }

    #[test]
    fn an_open_with_an_in_memory_store_names_the_host_io_member() {
        let (default, _) = statement(&emitter(), open_op(true), &[]);
        assert_eq!(default["open"]["host_io"], "hostIo");
        let (named, _) = statement(&emitter(), open_op(true), &[("browser.host_io", "io")]);
        assert_eq!(named["open"]["host_io"], "io");
    }
}

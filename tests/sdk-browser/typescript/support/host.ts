// SPDX-License-Identifier: MIT
// The lane host of `make sdk-call-typescript-browser`: Node drives headless
// Chromium through the generated Cucumber steps and holds what ran to what the
// generator declared (census-manifest.json and generated/pages.ts).
//
// What the lane owns, and nothing else (every policy is the SDK's):
//   - the page origin http://localhost:<p1>, which serves a blank document and
//     the wasm module the package loads, and forwards every other path to the
//     sdk-call fixture (the BFF shape);
//   - the second service origin http://localhost:<p2>, a second fixture that
//     allows the page origin by CORS with credentials; the document names it;
//   - the world of a scenario: its browser context, a page per tab, the
//     fixture's control plane, the answers of the SDK and what the origins
//     served;
//   - the census and evidence under $SDK_BROWSER_EVIDENCE.
//
// The SDK runs in the pages through the exports of generated/pages.ts, which
// generated/steps.ts runs with @brefwiz/page-bridge.
//
// Environment: SDK_BROWSER_PLAN (census-manifest.json), SDK_BROWSER_METHODS
// (l2-methods.json, whose exports of the sdk-browser-host surface the census
// requires the run to reach), SDK_BROWSER_FIXTURE_BIN (the fixture binary),
// SDK_BROWSER_EVIDENCE (output directory), SDK_BROWSER_WORK (scratch
// directory), SDK_BROWSER_CHROMIUM (the browser the CI image bakes; never
// downloaded here).
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { createReadStream, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import http from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { After, AfterAll, Before, BeforeAll, setDefaultTimeout, setWorldConstructor, Status } from "@cucumber/cucumber";
import { pageBridge } from "@brefwiz/page-bridge";
import type { Browser, BrowserContext, CDPSession, Page } from "playwright-core";

import { requiredEndpoints, unreached } from "./census.ts";

// Each wait in a step has its own 5 s deadline. The step ceiling sits well above
// it so that the step's assertion, which names what never happened, is what fails.
setDefaultTimeout(30_000);

const WAIT_MS = 5000;
const SETTLE_MS = 250;

const pages = pageBridge(import.meta.url, "../generated/pages.ts");

const laneRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const env = (name: string): string => {
  const value = process.env[name];
  if (value === undefined || value === "") throw new Error(`sdk-call-typescript-browser: ${name} is not set`);
  return value;
};

interface Request {
  path: string;
  headers: Record<string, unknown>;
}
interface Seen {
  requests: Request[];
  reset(): void;
}
interface Origin {
  name: string;
  server: http.Server;
  seen: Seen;
  port: number;
}
interface Result {
  id: string;
  passed: boolean;
  failure: string | null;
  millis: number;
}
interface Host {
  evidence: string;
  declaredIds: string[];
  /** The slug of the scenario each declared title names. */
  slugs: Map<string, string>;
  /** The endpoints of the exports of the sdk-browser-host surface; each must be requested by some scenario. */
  required: string[];
  /** The paths every scenario requested of the page origin or the second origin. */
  requested: Set<string>;
  fixtures: { child: ChildProcess; address: URL }[];
  page: Origin;
  second: Origin;
  pageOriginUrl: string;
  browser: Browser;
  results: Result[];
}

let host: Host | undefined;
const held = (): Host => {
  if (host === undefined) throw new Error("sdk-call-typescript-browser: the lane host is not started");
  return host;
};

/** Starts the real fixture on a free loopback port and answers its address. */
async function fixture(label: string): Promise<{ child: ChildProcess; address: URL }> {
  const child = spawn(env("SDK_BROWSER_FIXTURE_BIN"), [], {
    env: { ...process.env, SDK_CALL_FIXTURE_BIND: "127.0.0.1:0" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  const address = await new Promise<string>((done, fail) => {
    let text = "";
    child.once("exit", (code) => fail(new Error(`${label}: the fixture exited ${code} before it served`)));
    child.stdout!.on("data", (chunk) => {
      text += chunk;
      const hit = /^SDK_CALL_FIXTURE=(.+)$/m.exec(text);
      if (hit) done(hit[1]!.trim());
    });
  });
  return { child, address: new URL(address) };
}

/** One origin: forwards to `upstream`, counts and records what reached it, and serves `statics` first. */
function origin(
  name: string,
  upstream: URL,
  { statics = {}, allow = null }: { statics?: Record<string, { file: string; type: string }>; allow?: string | null } = {},
): Promise<Origin> {
  const seen: Seen = { requests: [], reset() { this.requests.length = 0; } };
  const server = http.createServer((req, res) => {
    const path = new URL(req.url!, "http://x").pathname;
    // The browser's own icon probe is no request of the SDK and is never counted.
    if (path === "/favicon.ico") {
      res.writeHead(204).end();
      return;
    }
    if (allow !== null) {
      res.setHeader("vary", "origin");
      res.setHeader("access-control-allow-origin", allow);
      res.setHeader("access-control-expose-headers", "Connect-Protocol-Version, Connect-Content-Encoding, Connect-Accept-Encoding, Grpc-Status, Grpc-Message, Grpc-Status-Details-Bin, Content-Encoding, Retry-After");
      res.setHeader("access-control-allow-credentials", "true");
      res.setHeader("access-control-allow-headers", (req.headers["access-control-request-headers"] as string | undefined) ?? "*");
      res.setHeader("access-control-allow-methods", "POST, GET, OPTIONS");
      if (req.method === "OPTIONS") {
        res.writeHead(204).end();
        return;
      }
    }
    const asset = statics[path];
    if (asset !== undefined) {
      res.setHeader("content-type", asset.type);
      createReadStream(asset.file).pipe(res);
      return;
    }
    seen.requests.push({ path, headers: { ...req.headers } });
    const forward = http.request(
      { host: upstream.hostname, port: upstream.port, path: req.url, method: req.method, headers: { ...req.headers, host: upstream.host } },
      (answer) => {
        res.writeHead(answer.statusCode ?? 502, answer.headers);
        answer.pipe(res);
      },
    );
    forward.on("error", () => res.writeHead(502).end());
    req.pipe(forward);
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done({ name, server, seen, port: (server.address() as { port: number }).port })));
}

/** The wasm modules of the installed package, each served beside the document that loads it. */
function wasmAssets(): Record<string, { file: string; type: string }> {
  const dist = join(laneRoot, "node_modules", "@brefwiz", "api-bones-test-service-sdk", "dist", "generated-l2");
  const modules = readdirSync(dist).filter((name) => name.endsWith(".wasm"));
  if (modules.length === 0) throw new Error(`sdk-call-typescript-browser: ${dist} holds no wasm module`);
  return Object.fromEntries(modules.map((name) => [`/${name}`, { file: join(dist, name), type: "application/wasm" }]));
}

BeforeAll({ timeout: 120_000 }, async function () {
  const evidence = resolve(env("SDK_BROWSER_EVIDENCE"));
  const work = resolve(env("SDK_BROWSER_WORK"));
  mkdirSync(evidence, { recursive: true });
  mkdirSync(work, { recursive: true });

  const declared = JSON.parse(readFileSync(env("SDK_BROWSER_PLAN"), "utf8")) as { scenarios?: { slug: string; title: string }[] };
  const declaredIds = (declared.scenarios ?? []).map((s) => s.slug).sort();
  const slugs = new Map((declared.scenarios ?? []).map((s) => [s.title, s.slug]));

  // Before anything starts: a document that names no sdk-browser-host endpoint leaves the census nothing to require.
  const required = requiredEndpoints(readFileSync(env("SDK_BROWSER_METHODS"), "utf8"), "sdk-browser-host");

  const fixtures = [await fixture("page origin"), await fixture("second origin")];

  // The page is a blank document that names the second origin.
  const pageHtml = join(work, "index.html");
  const page = await origin("page", fixtures[0]!.address, {
    statics: { "/": { file: pageHtml, type: "text/html" }, ...wasmAssets() },
  });
  const pageOriginUrl = `http://localhost:${page.port}`;
  const second = await origin("second", fixtures[1]!.address, { allow: pageOriginUrl });
  writeFileSync(
    pageHtml,
    `<!doctype html><meta charset="utf-8"><meta name="sdk-browser-second-origin" content="http://localhost:${second.port}"><title>sdk-browser</title>`,
  );

  const browser = await pages
    .launch({ executablePath: process.env.SDK_BROWSER_CHROMIUM || undefined, args: ["--no-sandbox"] })
    .catch((error: Error) => {
      for (const f of fixtures) f.child.kill();
      throw new Error(`sdk-call-typescript-browser: no Chromium: ${error.message}`);
    });

  host = { evidence, declaredIds, slugs, required, requested: new Set(), fixtures, page, second, pageOriginUrl, browser, results: [] };
});

/** What the SDK answered to an op: its value, or the refusal. */
type Answer = { ok: unknown } | { refused: Record<string, unknown> };

/** One scenario's world: its own browser context, its tabs, and what the generated steps establish. */
export class BrowserWorld {
  id = "";
  started = Date.now();
  context!: BrowserContext;
  /** The session the latest opened session answered with. */
  session: unknown = null;
  /** How many requests the page origin had served before the latest question of who the caller is. */
  mark = 0;
  private token: string | null = null;
  private tabs = new Map<string, Page>();
  private cdp = new Map<string, CDPSession>();
  private holding = new Set<string>();
  private answers: { answer: Answer; judged: boolean }[] = [];

  async begin(title: string): Promise<void> {
    const h = held();
    const slug = h.slugs.get(title);
    if (slug === undefined) throw new Error(`the generator declared no scenario titled ${JSON.stringify(title)}`);
    this.id = slug;
    this.started = Date.now();
    h.page.seen.reset();
    h.second.seen.reset();
    this.context = await h.browser.newContext();
    await this.openTab("A");
  }

  async openTab(name: string): Promise<void> {
    const tab = await this.context.newPage();
    await tab.goto(`${held().pageOriginUrl}/`);
    this.tabs.set(name, tab);
  }

  tab(name: string): Page {
    const found = this.tabs.get(name);
    if (found === undefined) throw new Error(`no tab ${name}`);
    return found;
  }

  /** Reloads a tab, which resets its world: it holds no SDK afterwards. */
  async reload(name: string): Promise<void> {
    await this.tab(name).reload();
    for (const key of this.holding) if (key.startsWith(`${name}/`)) this.holding.delete(key);
  }

  /** Whether the tab holds an SDK of the base address. */
  holds(tab: string, base: string): boolean {
    return this.holding.has(`${tab}/${base}`);
  }

  hold(tab: string, base: string): void {
    this.holding.add(`${tab}/${base}`);
  }

  private async devtools(name: string): Promise<CDPSession> {
    const session = this.cdp.get(name) ?? (await this.context.newCDPSession(this.tab(name)));
    this.cdp.set(name, session);
    return session;
  }

  async freeze(name: string): Promise<void> {
    await (await this.devtools(name)).send("Page.setWebLifecycleState", { state: "frozen" });
  }

  async activate(name: string): Promise<void> {
    await (await this.devtools(name)).send("Page.setWebLifecycleState", { state: "active" });
    await this.tab(name).bringToFront();
  }

  /** The control plane of the page origin's fixture, reached past the origin so that no request of it counts as one of the SDK. */
  private async control(path: string, body: object): Promise<Record<string, unknown>> {
    const response = await fetch(new URL(path, held().fixtures[0]!.address), { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
    return (await response.json()) as Record<string, unknown>;
  }

  async beginScenario(program: string): Promise<void> {
    const begun = await this.control("/scenario", { slug: this.id, program_sha256: program });
    assert.equal(typeof begun.token, "string", String(begun.text ?? "the fixture opened no scenario"));
    this.token = begun.token as string;
  }

  async fixture(op: object): Promise<void> {
    const answer = await this.control("/op", { token: this.token, op });
    assert.equal(answer.ok, true, String(answer.text ?? "the fixture refused an op"));
  }

  /** Closes the scenario: every refusal was judged and the fixture is satisfied. */
  async endScenario(): Promise<void> {
    const unjudged = this.answers.filter((each) => "refused" in each.answer && !each.judged);
    assert.deepEqual(unjudged.map((each) => each.answer), [], "refusals that were never judged");
    const ended = await this.control("/scenario/end", { token: this.token });
    assert.equal(ended.ok, true, String(ended.text ?? "the fixture closed the scenario red"));
  }

  answer(answer: unknown): void {
    this.answers.push({ answer: answer as Answer, judged: false });
  }

  /** The answer `back` answers before the latest one. */
  private past(back: number): { answer: Answer; judged: boolean } {
    const found = this.answers.at(-1 - back);
    assert.ok(found !== undefined, `no answer ${back} before the latest`);
    return found;
  }

  /** The value of an answer that is no refusal. */
  ok(back: number): unknown {
    const { answer } = this.past(back);
    assert.ok("ok" in answer, `the call was refused: ${JSON.stringify(answer)}`);
    return answer.ok;
  }

  /** The refusal of an answer, which this judges. */
  refused(back: number): Record<string, unknown> {
    const found = this.past(back);
    assert.ok("refused" in found.answer, `the call was not refused: ${JSON.stringify(found.answer)}`);
    found.judged = true;
    return found.answer.refused;
  }

  keepSession(): void {
    const { answer } = this.past(0);
    if ("ok" in answer) this.session = answer.ok;
  }

  /** What an origin served for the SDK since the scenario began. */
  requests(which: string): Request[] {
    return (which === "second" ? held().second : held().page).seen.requests;
  }

  /** The latest request of the page origin. */
  /** The whole identity the test service SDK states: its package's version, its core crate's, then `suffix`. */
  sdkIdentity(suffix: string): string {
    const tests = resolve(laneRoot, "../..");
    const manifest = join(tests, "../api-bones-test-service-sdk-ts/package.json");
    const { version } = JSON.parse(readFileSync(manifest, "utf8")) as { version: string };
    const core = /^version = "([^"]+)"/m.exec(readFileSync(join(tests, "l2/Cargo.toml"), "utf8"))?.[1];
    assert.ok(core, "the core crate states its version");
    return `typescript/${version};core=${core}${suffix}`;
  }

  latest(): Request {
    const latest = this.requests("page").at(-1);
    assert.ok(latest !== undefined, "the page origin served no request");
    return latest;
  }

  /** What `read` answers once its signals settled: reached `times`, and after no more came. */
  async settled(times: number, read: () => Promise<unknown>): Promise<unknown> {
    const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
    const deadline = Date.now() + WAIT_MS;
    while (Number(await read()) < times && Date.now() < deadline) await sleep(50);
    await sleep(SETTLE_MS);
    return read();
  }

  /** The refusals the scenario met: a later step fails on what an earlier refusal never produced. */
  refusals(): string {
    return this.answers.flatMap((each) => ("refused" in each.answer ? [`\nrefused: ${JSON.stringify(each.answer.refused)}`] : [])).join("");
  }

  async close(): Promise<void> {
    await this.context.close();
  }
}
setWorldConstructor(BrowserWorld);

Before(async function (this: BrowserWorld, { pickle }) {
  await this.begin(pickle.name);
  // What a page throws or logs as an error is the first evidence of a failed scenario.
  this.context.on("console", (message) => message.type() === "error" && console.error(`[${this.id}] console: ${message.text()}`));
  this.context.on("weberror", (error) => console.error(`[${this.id}] page error: ${error.error()}`));
});

After(async function (this: BrowserWorld, { result }) {
  let failure = result?.status === Status.PASSED ? null : (result?.message ?? String(result?.status));
  if (failure === null) failure = await this.endScenario().then(() => null, (error: Error) => error.message);
  if (failure !== null) {
    failure += this.refusals();
    console.error(`[${this.id}] ${failure}`);
  }
  for (const origin of [held().page, held().second]) for (const request of origin.seen.requests) held().requested.add(request.path);
  await this.close();
  held().results.push({ id: this.id, passed: failure === null, failure, millis: Date.now() - this.started });
  if (failure !== null && result?.status === Status.PASSED) throw new Error(failure);
});

/** The exports of the page module that no step ran, by the bridge's own record of what ran. */
function unrun(): string[] {
  const module = resolve(laneRoot, "generated", "pages.ts");
  const ran = (globalThis as unknown as Record<symbol, Set<string> | undefined>)[Symbol.for("@brefwiz/page-bridge.census")];
  const declared = [...readFileSync(module, "utf8").matchAll(/^export async function (\w+)\(/gm)].map((hit) => hit[1]!);
  return declared.filter((key) => !ran?.has(`${realpathSync(module)}#${key}`));
}

AfterAll(async function () {
  const h = held();
  await h.browser.close();
  for (const o of [h.page, h.second]) o.server.close();
  for (const f of h.fixtures) f.child.kill();

  const lines = [
    { line: "run", lane: "typescript-browser", scenarios: h.results.length },
    ...h.results.map((r) => ({ line: "scenario", ...r })),
  ];
  writeFileSync(join(h.evidence, "browser-results.jsonl"), lines.map((l) => JSON.stringify(l)).join("\n") + "\n");

  // The census: what ran is exactly what the generator declared.
  const ran = h.results.map((r) => r.id).sort();
  const problems: string[] = [];
  if (JSON.stringify(ran) !== JSON.stringify(h.declaredIds)) problems.push(`the lane ran ${JSON.stringify(ran)}; the generator declared ${JSON.stringify(h.declaredIds)}`);
  const idle = unrun();
  if (idle.length > 0) problems.push(`no step ran the page exports ${JSON.stringify(idle)}`);
  const missing = unreached(h.required, h.requested);
  if (missing.length > 0) problems.push(`no scenario reached the endpoints of the sdk-browser-host exports: ${JSON.stringify(missing)}`);
  if (problems.length > 0) throw new Error(`sdk-call-typescript-browser:\n${problems.join("\n")}`);
});

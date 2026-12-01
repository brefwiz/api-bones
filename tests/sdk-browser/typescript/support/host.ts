// SPDX-License-Identifier: MIT
// The lane host of `make sdk-call-typescript-browser`: Node drives headless
// Chromium over the bundle of the generated TypeScript suite and holds the
// scenarios it ran to the set the generator declared (census-manifest.json).
//
// What the lane owns, and nothing else (every policy is the SDK's):
//   - the page origin http://localhost:<p1>, which serves the bundle and the
//     wasm module the package loads beside it, and forwards every other path to
//     the sdk-call fixture (the BFF shape);
//   - the second service origin http://localhost:<p2>, a second fixture that
//     allows the page origin by CORS with credentials;
//   - one browser context per scenario, a page per tab, and the commands a
//     scenario sends back through `window.__lane`;
//   - the census and evidence under $SDK_BROWSER_EVIDENCE.
//
// The generated bundle exposes `window.__sdkBrowser = { scenarios, run(id, lane), tab(name, op, args) }`:
// `run` executes a whole scenario in tab A, calling `lane.<command>` for what
// only the host can do (`origins`, `openTab`, `reload`, `onTab`, `freeze`,
// `activate`, `served`, `seen`; every one answers a Promise); `tab` runs one
// generated op in the page it is called on, which `lane.onTab(name, op, args)`
// reaches for any named tab. `seen(which)` answers `{ path, headers }` per request
// that reached the fixture of "page" or "second" in this scenario.
//
// The generated steps call `BrowserWorld.runScenario(slug)` for the bundle scenario they
// stand for; the hooks below own everything else.
//
// Environment: SDK_BROWSER_BUNDLE (the entry the generator wrote),
// SDK_BROWSER_PLAN (census-manifest.json), SDK_BROWSER_METHODS (l2-methods.json,
// whose exports of the sdk-browser-host surface the census requires the run to
// reach), SDK_BROWSER_FIXTURE_BIN (the fixture binary), SDK_BROWSER_EVIDENCE (output directory), SDK_BROWSER_WORK (scratch
// directory), SDK_BROWSER_CHROMIUM (the browser the CI image bakes; never
// downloaded here).
import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { createReadStream, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { After, AfterAll, Before, BeforeAll, setDefaultTimeout, setWorldConstructor, Status } from "@cucumber/cucumber";
import { chromium } from "playwright";
import type { Browser, BrowserContext, CDPSession, Page } from "playwright";

import { requiredEndpoints, unreached } from "./census.ts";

// A whole bundle scenario runs inside one step, and each wait in the page has its own 5 s deadline. The
// step ceiling sits well above them so that the page's assertion, which names what never happened, is what fails.
setDefaultTimeout(30_000);

const laneRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const env = (name: string): string => {
  const value = process.env[name];
  if (value === undefined || value === "") throw new Error(`sdk-call-typescript-browser: ${name} is not set`);
  return value;
};

interface Seen {
  requests: { path: string; headers: Record<string, unknown> }[];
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
  /** The endpoints of the exports of the sdk-browser-host surface; each must be requested by some scenario. */
  required: string[];
  /** The paths every scenario requested of the page origin or the second origin. */
  requested: Set<string>;
  fixtures: { child: ChildProcess; address: URL }[];
  page: Origin;
  second: Origin;
  pageOriginUrl: string;
  secondOriginUrl: string;
  browser: Browser;
  executed: string[];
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
    // Plain http on loopback: a Workload API socket in the CI environment would make the fixture terminate mTLS.
    env: { ...process.env, SDK_CALL_FIXTURE_BIND: "127.0.0.1:0", SPIFFE_ENDPOINT_SOCKET: undefined },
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

/**
 * Bundles the generated suite into the one module the page loads, with the esbuild binary of the lane's own install.
 * The package locates its wasm module relative to `import.meta.url`, which only a module output keeps.
 */
const bundle = (entry: string, outfile: string): Promise<void> =>
  new Promise((done, fail) => {
    const child = spawn(
      join(laneRoot, "node_modules", ".bin", "esbuild"),
      [entry, "--bundle", "--format=esm", "--platform=browser", "--conditions=browser,import", `--outfile=${outfile}`, "--log-level=warning"],
      { env: { ...process.env, NODE_PATH: join(laneRoot, "node_modules") }, stdio: "inherit" },
    );
    child.on("error", fail);
    child.on("exit", (code) => (code === 0 ? done() : fail(new Error(`sdk-call-typescript-browser: esbuild exited ${code}`))));
  });

/** The wasm modules of the installed package, each served beside the bundle that loads it. */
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

  const declared = JSON.parse(readFileSync(env("SDK_BROWSER_PLAN"), "utf8")) as { scenarios?: { slug: string }[] };
  const declaredIds = (declared.scenarios ?? []).map((s) => s.slug).sort();

  // Before anything starts: a document that names no sdk-browser-host endpoint leaves the census nothing to require.
  const required = requiredEndpoints(readFileSync(env("SDK_BROWSER_METHODS"), "utf8"), "sdk-browser-host");

  const fixtures = [await fixture("page origin"), await fixture("second origin")];

  // The page is a blank document; the bundle is the one script it loads.
  const bundlePath = join(work, "bundle.js");
  await bundle(resolve(env("SDK_BROWSER_BUNDLE")), bundlePath);
  const pageHtml = join(work, "index.html");
  writeFileSync(pageHtml, '<!doctype html><meta charset="utf-8"><title>sdk-browser</title><script type="module" src="/__bundle.js"></script>');

  const page = await origin("page", fixtures[0]!.address, {
    statics: { "/": { file: pageHtml, type: "text/html" }, "/__bundle.js": { file: bundlePath, type: "text/javascript" }, ...wasmAssets() },
  });
  const pageOriginUrl = `http://localhost:${page.port}`;
  const second = await origin("second", fixtures[1]!.address, { allow: pageOriginUrl });
  const secondOriginUrl = `http://localhost:${second.port}`;

  const launch: Parameters<typeof chromium.launch>[0] = { headless: true, args: ["--no-sandbox"] };
  if (process.env.SDK_BROWSER_CHROMIUM) launch.executablePath = process.env.SDK_BROWSER_CHROMIUM;
  const browser = await chromium.launch(launch).catch((error: Error) => {
    for (const f of fixtures) f.child.kill();
    throw new Error(`sdk-call-typescript-browser: no Chromium: ${error.message}`);
  });

  const probe = await browser.newContext();
  const first = await probe.newPage();
  await first.goto(`${pageOriginUrl}/`);
  const executed = await first.evaluate(() => (window as any).__sdkBrowser?.scenarios ?? []);
  await probe.close();

  host = { evidence, declaredIds, required, requested: new Set(), fixtures, page, second, pageOriginUrl, secondOriginUrl, browser, executed, results: [] };
});

/** One scenario's world: its own browser context, its tabs, and the commands the bundle sends back. */
export class BrowserWorld {
  id = "";
  started = Date.now();
  context!: BrowserContext;
  private tabs = new Map<string, Page>();
  private cdp = new Map<string, CDPSession>();
  private reloading: Promise<unknown> | null = null;

  async begin(): Promise<void> {
    const h = held();
    this.context = await h.browser.newContext();
    h.page.seen.reset();
    h.second.seen.reset();
    this.started = Date.now();
    // Installed before the first page so every tab of the context has the binding from its first document.
    await this.context.exposeBinding("__lane", async (_source, command: string, ...args: unknown[]) => {
      const run = (this.lane as Record<string, (...a: unknown[]) => unknown>)[command];
      if (typeof run !== "function") throw new Error(`no lane command ${command}`);
      return run(...args);
    });
  }

  private async open(name: string): Promise<Page> {
    const tab = await this.context.newPage();
    await tab.goto(`${held().pageOriginUrl}/`);
    this.tabs.set(name, tab);
    return tab;
  }

  private tab(name: string): Page {
    const found = this.tabs.get(name);
    if (found === undefined) throw new Error(`no tab ${name}`);
    return found;
  }

  private async session(name: string): Promise<CDPSession> {
    const session = this.cdp.get(name) ?? (await this.context.newCDPSession(this.tab(name)));
    this.cdp.set(name, session);
    return session;
  }

  /** The refusals tab A recorded for the scenario: a later op fails on what an earlier refusal never produced. */
  async refusals(): Promise<string> {
    const run = await this.tabs.get("A")?.evaluate(() => sessionStorage.getItem("sdk-browser-lane/run"));
    if (!run) return "";
    const values = Object.entries((JSON.parse(run) as { values: Record<string, { refused?: unknown }> }).values);
    return values.flatMap(([id, outcome]) => (outcome.refused === undefined ? [] : [`\n${id} was refused: ${JSON.stringify(outcome.refused)}`])).join("");
  }

  readonly lane = {
    origins: () => ({ page: held().pageOriginUrl, second: held().secondOriginUrl }),
    openTab: async (name: string) => void (await this.open(name)),
    reload: async (name: string) => {
      const done = this.tab(name).reload();
      if (name === "A") this.reloading = done;
      await done;
    },
    onTab: (name: string, op: string, args: unknown) => this.tab(name).evaluate(([n, o, a]) => (window as any).__sdkBrowser.tab(n, o, a), [name, op, args]),
    freeze: async (name: string) => {
      await (await this.session(name)).send("Page.setWebLifecycleState", { state: "frozen" });
    },
    activate: async (name: string) => {
      await (await this.session(name)).send("Page.setWebLifecycleState", { state: "active" });
      await this.tab(name).bringToFront();
    },
    served: (which: string) => (which === "second" ? held().second : held().page).seen.requests.length,
    seen: (which: string) => (which === "second" ? held().second : held().page).seen.requests,
  };

  /** Runs the bundle scenario `slug` in tab A; the entry resumes from its session store after a reload of A. */
  async runScenario(id: string): Promise<void> {
    this.id = id;
    const a = await this.open("A");
    for (let attempt = 1; ; attempt++) {
      try {
        await a.evaluate(
          (scenario) => (window as any).__sdkBrowser.run(scenario, new Proxy({}, { get: (_t, command) => (...args: unknown[]) => (window as any).__lane(command, ...args) })),
          id,
        );
        return;
      } catch (error) {
        // Reloading tab A destroys the page that runs the scenario.
        const message = String((error as Error)?.message ?? error);
        if (attempt >= 5 || this.reloading === null || !/navigat|destroyed/i.test(message)) throw error;
        await this.reloading.catch(() => {});
        this.reloading = null;
        await a.waitForLoadState("load");
      }
    }
  }
}
setWorldConstructor(BrowserWorld);

Before(async function (this: BrowserWorld) {
  await this.begin();
  // What a page throws or logs as an error is the first evidence of a failed scenario.
  this.context.on("console", (message) => message.type() === "error" && console.error(`[${this.id}] console: ${message.text()}`));
  this.context.on("weberror", (error) => console.error(`[${this.id}] page error: ${error.error()}`));
});

After(async function (this: BrowserWorld, { result }) {
  const passed = result?.status === Status.PASSED;
  const refusals = passed ? "" : await this.refusals().catch((error: Error) => `\nthe refusals of tab A are unreadable: ${error.message}`);
  if (refusals !== "") console.error(`[${this.id}]${refusals}`);
  const failure = passed ? null : `${result?.message ?? String(result?.status)}${refusals}`;
  for (const origin of [held().page, held().second]) for (const request of origin.seen.requests) held().requested.add(request.path);
  await this.context.close();
  held().results.push({ id: this.id, passed, failure, millis: Date.now() - this.started });
});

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
  if (JSON.stringify([...h.executed].sort()) !== JSON.stringify(h.declaredIds)) problems.push(`the bundle holds ${JSON.stringify(h.executed)}; the generator declared ${JSON.stringify(h.declaredIds)}`);
  const missing = unreached(h.required, h.requested);
  if (missing.length > 0) problems.push(`no scenario reached the endpoints of the sdk-browser-host exports: ${JSON.stringify(missing)}`);
  if (problems.length > 0) throw new Error(`sdk-call-typescript-browser:\n${problems.join("\n")}`);
});

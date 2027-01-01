// SPDX-License-Identifier: MIT
/**
 * The api-bones test service, run as its own process: the
 * `Widgets`, `Numbers` and `Events` services of the test contract on one
 * loopback address, recording what each request carried. It is the TypeScript
 * twin of the Rust lane's server in `tests/sdk-call/rust/tests/sdk_call.rs`.
 *
 * Callers reach the services only over the wire, through the generated
 * wrapper. They script and read the server through a control endpoint on a
 * second address (`POST /reset`, `POST /configure`, `GET /seen`,
 * `GET /unprocessed`, `POST /seen/clear`, `POST /alias`, `GET /alias/connections`, `POST /ack/<id>`).
 *
 * A CORS preflight (`OPTIONS` naming an `Origin`) is answered on the services'
 * address for loopback origins only; any other origin is refused with no CORS
 * header. Every other answer on that address, error and stream included,
 * carries the loopback origin back with the credentials grant so a page can
 * read it; an answer to any other origin carries no CORS header.
 *
 * Failures are scripted per request count and spent one request at a time:
 * `unavailable`, `unauthenticated` and `failing` (internal, which the SDK does
 * not retry) answer the next N requests; `exhausted` answers the next N as
 * resource exhausted with a `retry-after` of the scripted seconds;
 * `expireAtPage` refuses the cursor of one page as expired for the next N
 * requests of it. A list of widget parts answers the parts of the widget the
 * request names.
 *
 * The caller's credential state lives in the steps process. A scripted change
 * of the caller (`switchTo`, `switchOnPage`, `refreshTo`) is published on
 * stdout as one JSON line `{"event":"caller","id":N,...}`; the server holds the
 * response until the steps process has applied it and acked it on the control
 * endpoint, so the order is the protocol's, never a timing.
 *
 * The server narrates its decisions on stderr, one line `sdk-call-server
 * {json}` each, in time order with the steps' own output: every scenario reset,
 * every list request (cursor, the revision-cache headers it carried, the answer
 * it got), every stream tick and every client abort, with milliseconds since
 * process start (`t`) and since the request began (`ms`).
 *
 * Startup prints one JSON line `{"ready":true,"url":...,"control":...}`; the
 * process ends when its stdin closes.
 */

import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import * as http2 from "node:http2";
import type { AddressInfo } from "node:net";
import { setTimeout as delay } from "node:timers/promises";
import { create, toBinary, type DescMessage, type DescMethodServerStreaming, type DescMethodUnary, type DescService, type MessageShape } from "@bufbuild/protobuf";
import { Code, ConnectError } from "@connectrpc/connect";
import { connectNodeAdapter } from "@connectrpc/connect-node";
import { encodeErrorInfo, encodeValidationFailure, VALIDATION_FAILURE_TYPE, type ErrorArg } from "@brefwiz/api-bones-connect";
import { contractRegistry } from "./contract.js";
import { refuse } from "./control-guard.js";
import { Listener, type Handle } from "./listener.js";
import { preflight, responseHeaders } from "./cors.js";
import { expiring, failing, throttled } from "./throttle.js";
import type { Patch, Seen, WidgetRefusal, WidgetViolation } from "./types.js";

/** The emitter of the service refusals `refusedWidgets` raises. */
const WIDGET_EMITTER = "api-bones-test-service";

/** A detail of the violation type whose one byte is a truncated message. */
const UNREADABLE_VIOLATION = Uint8Array.of(0x0a);

function violationDetail(violation: WidgetViolation): { type: string; value: Uint8Array } {
  if ("unreadable" in violation) return { type: VALIDATION_FAILURE_TYPE, value: UNREADABLE_VIOLATION };
  const args = new Map<string, ErrorArg>();
  if (violation.bound !== undefined) args.set(violation.rule, { kind: "int64", value: BigInt(violation.bound) });
  return { type: VALIDATION_FAILURE_TYPE, value: encodeValidationFailure({ field: violation.field, message: "", rule: violation.rule, args }) };
}

/** The refusal of an invalid request: the platform code with no emitter, then one detail per violation, in order. */
function invalidRefusal(refusal: WidgetRefusal): ConnectError {
  if (refusal.violations === undefined || refusal.holder !== undefined || refusal.until !== undefined) throw new Error("VALIDATION_FAILED names violations and no holder or instant");
  const error = new ConnectError("the widget is refused", Code.InvalidArgument);
  error.details.push({ type: "bones.v1.ErrorInfo", value: encodeErrorInfo({ code: refusal.code, emitter: "" }) });
  error.details.push(...refusal.violations.map(violationDetail));
  return error;
}

/** The refusal of a request over a limit of the plan: the platform code with no emitter, the requirement beside it, and a `retry-after`. */
function planRefusal(refusal: WidgetRefusal): ConnectError {
  if (refusal.limit === undefined) throw new Error("PLAN_LIMIT_REACHED names a limit");
  // `bones.v1.PLAN_REQUIREMENT_KIND_LIMIT_REACHED` is 2.
  const { productCode, item, used, allowed, retryAfterSeconds, kind = 2 } = refusal.limit;
  const desc = contractRegistry().getMessage("bones.v1.PlanRequirement");
  if (desc === undefined) throw new Error("the contract names no bones.v1.PlanRequirement");
  const requirement = create(desc, { productCode, item, kind, used: BigInt(used), allowed: BigInt(allowed) } as never);
  const error = new ConnectError("the widget is refused", Code.ResourceExhausted, { "retry-after": String(retryAfterSeconds) });
  error.details.push({ type: "bones.v1.ErrorInfo", value: encodeErrorInfo({ code: refusal.code, emitter: "" }) });
  error.details.push({ type: desc.typeName, value: toBinary(desc, requirement) });
  if (refusal.further !== undefined) {
    const { code, emitter, missingUnits } = refusal.further;
    const args = new Map<string, ErrorArg>([["missing_units", { kind: "int64", value: BigInt(missingUnits) }]]);
    error.details.push({ type: "bones.v1.ErrorInfo", value: encodeErrorInfo({ code, emitter, args }) });
  }
  return error;
}

/** The refusal a `GetWidget` of a refused widget answers: the Connect code names the platform code, the info names the service code and the one argument its message takes. */
function widgetRefusal(refusal: WidgetRefusal): ConnectError {
  if (refusal.code === "VALIDATION_FAILED") return invalidRefusal(refusal);
  if (refusal.code === "PLAN_LIMIT_REACHED") return planRefusal(refusal);
  if (refusal.violations !== undefined) throw new Error(`\`${refusal.code}\` names no violation`);
  const args = new Map<string, ErrorArg>();
  let code: Code;
  switch (refusal.code) {
    case "WIDGET_LOCKED":
      // With no holder the refusal omits the argument its code declares.
      if (refusal.until !== undefined) throw new Error("WIDGET_LOCKED names no instant");
      if (refusal.holder !== undefined) args.set("holder", { kind: "string", value: refusal.holder });
      code = Code.Aborted;
      break;
    case "WIDGET_EMBARGOED": {
      if (refusal.until === undefined || refusal.holder !== undefined) throw new Error("WIDGET_EMBARGOED names an instant and no holder");
      const at = Date.parse(refusal.until);
      if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/.test(refusal.until) || Number.isNaN(at)) throw new Error(`\`${refusal.until}\` is not an RFC 3339 instant`);
      args.set("until", { kind: "timestamp", seconds: BigInt(Math.floor(at / 1000)), nanos: (((at % 1000) + 1000) % 1000) * 1_000_000 });
      code = Code.FailedPrecondition;
      break;
    }
    case "SHORT":
      if (refusal.missingUnits === undefined) throw new Error("SHORT names the missing units");
      args.set("missing_units", { kind: "int64", value: BigInt(refusal.missingUnits) });
      code = Code.Aborted;
      break;
    case "OVERLOADED":
      if (refusal.excessKilos === undefined) throw new Error("OVERLOADED names the excess kilos");
      args.set("excess_kilos", { kind: "double", value: refusal.excessKilos });
      code = Code.Aborted;
      break;
    case "WIDGET_RETIRED":
      if (refusal.holder !== undefined || refusal.until !== undefined) throw new Error("WIDGET_RETIRED names no argument");
      code = Code.Aborted;
      break;
    default:
      throw new Error(`\`${String(refusal.code)}\` is not a code of the test service`);
  }
  const error = new ConnectError("the widget is refused", code);
  error.details.push({ type: "bones.v1.ErrorInfo", value: encodeErrorInfo({ code: refusal.code, emitter: refusal.emitter ?? WIDGET_EMITTER, args }) });
  return error;
}

/** The request header that names the scenario a request was sent for. */
export const SCENARIO_TOKEN_HEADER = "x-sdk-call-scenario";

/** The scenario the server last heard of; every line it narrates names it. */
let scenario = "";

/** Writes one decision of the server on stderr, which the steps process passes through. */
function note(event: string, fields: Record<string, unknown> = {}): void {
  process.stderr.write(`sdk-call-server ${JSON.stringify({ event, scenario, t: Math.round(performance.now()), ...fields })}\n`);
}


interface Services {
  widgets: DescService;
  numbers: DescService;
  events: DescService;
  session: DescService;
}

let services: Services | undefined;

function contract(): Services {
  const registry = contractRegistry();
  services ??= {
    widgets: registry.getService("contract.v1.WidgetsService")!,
    numbers: registry.getService("contract.v1.NumbersService")!,
    events: registry.getService("contract.v1.EventsService")!,
    session: registry.getService("contract.v1.SessionService")!,
  };
  return services;
}

function method<T>(service: DescService, name: string): T {
  const found = service.methods.find((candidate) => candidate.name === name);
  if (found === undefined) throw new Error(`the contract has no method ${name}`);
  return found as T;
}

/** Spends one of the refusals `owed` still counts; whether one was owed. */
function spend(owed: { count: number }): boolean {
  if (owed.count <= 0) return false;
  owed.count -= 1;
  return true;
}

class SdkCallServer {
  /** The widgets the server holds, by id. */
  readonly widgets = new Map<string, string>();
  /** The kind of each widget, by widget id. */
  readonly kinds = new Map<string, string>();
  /** The color number of each widget, by widget id. */
  readonly colors = new Map<string, number>();
  /** How long the server takes to answer each widget, in milliseconds. */
  widgetDelayMs = 0;
  answerBaggage: string | undefined;
  redirectTo: string | undefined;
  /** The widgets `GetWidget` refuses ahead of serving them, by widget id. */
  readonly refusedWidgets = new Map<string, WidgetRefusal>();
  /** The pages of parts each widget has, by widget id; the cursor `cN` names page `N`. */
  readonly parts = new Map<string, string[][]>();
  /** Revision of the current scripted content; changes with every reset and every scripted list, so a cached chain never matches a later scenario. */
  private revisionCounter = 0;
  private get revision(): string {
    return `r${this.revisionCounter}`;
  }
  /** The pages the numbers server serves; the cursor `cN` names page `N`. */
  pages: number[][] = [];
  pageDelayMs = 0;
  ticks = 0;
  tickMs = 0;
  readonly seen: Seen[] = [];
  readonly unavailable = { count: 0 };
  readonly unauthenticated = { count: 0 };
  /** Whether a watch is refused as unauthenticated once its first tick is delivered. */
  unauthenticatedAfterTick = false;
  /** The throttles the server still answers, and the seconds each names in its `retry-after`. */
  readonly exhausted = { count: 0 };
  exhaustedRetryAfterSeconds = 0;
  readonly admitted = { count: 0 };
  /** The requests the server still answers as an internal failure. */
  readonly failing = { count: 0 };
  /** The requests the server still refuses for want of a new CSRF token. */
  readonly staleCsrf = { count: 0 };
  /** The HTTP/2 streams the server still refuses without processing them, and those it did. */
  readonly unprocessed = { owed: 0, refused: 0 };
  /** The subject the server switches the caller to while it handles a request. */
  switchTo: string | undefined;
  /** The subject the server switches the caller to while it handles the request for the zero-based page. */
  switchOnPage: { index: number; subject: string } | undefined;
  /** The `authorization` value the server gives the caller's source while it handles a request. */
  refreshTo: string | undefined;
  /** The zero-based page whose cursor the server refuses as expired, and how many more requests of it it refuses. */
  expireAtPage: { page: number; count: number } | undefined;
  /** Whether the numbers server answers with bytes no decoder reads. */
  garble = false;
  #server: Listener | undefined;
  #alias: Listener | undefined;
  #handle: Handle | undefined;
  /** Counts the resets, so a request tells whether its scenario was closed while it ran. */
  #epoch = 0;
  /**
   * The token of the scenario that runs; `undefined` between a reset and the next configure. A request
   * that carries a scenario token other than this one belongs to a closed scenario and is not served
   * as part of the running one; a request that carries none (the other lanes) is always admitted.
   */
  #token: string | undefined;

  get url(): string {
    const address = this.#server?.address() as AddressInfo | null | undefined;
    if (!address) throw new Error("the lane's server is not started");
    return `http://127.0.0.1:${address.port}`;
  }

  /** Forgets everything one scenario scripted or recorded, and closes what it left open. */
  async reset(): Promise<void> {
    note("reset", { seen: this.seen.length });
    this.#epoch += 1;
    this.#token = undefined;
    this.widgets.clear();
    this.kinds.clear();
    this.colors.clear();
    this.widgetDelayMs = 0;
    this.answerBaggage = undefined;
    this.redirectTo = undefined;
    this.refusedWidgets.clear();
    this.parts.clear();
    this.pages = [];
    this.revisionCounter += 1;
    this.pageDelayMs = 0;
    this.ticks = 0;
    this.tickMs = 0;
    this.seen.length = 0;
    this.unavailable.count = 0;
    this.unauthenticated.count = 0;
    this.unauthenticatedAfterTick = false;
    this.exhausted.count = 0;
    this.exhaustedRetryAfterSeconds = 0;
    this.admitted.count = 0;
    this.failing.count = 0;
    this.staleCsrf.count = 0;
    this.#sessions = 0;
    this.unprocessed.owed = 0;
    this.unprocessed.refused = 0;
    this.switchTo = undefined;
    this.switchOnPage = undefined;
    this.refreshTo = undefined;
    this.expireAtPage = undefined;
    this.garble = false;
    releaseHeld();
    this.#server?.closeAllConnections();
    const alias = this.#alias;
    this.#alias = undefined;
    if (alias !== undefined) {
      alias.closeAllConnections();
      await new Promise<void>((resolve) => alias.close(() => resolve()));
    }
  }

  /** A `note` for a request that starts now: silent once a reset has closed its scenario. */
  #narrator(): typeof note {
    const epoch = this.#epoch;
    return (event, fields) => {
      if (epoch === this.#epoch) note(event, fields);
    };
  }

  /** Applies what a scenario scripts; a `null` clears a scripted change. */
  configure(patch: Patch): void {
    if (patch.token !== undefined) this.#token = patch.token;
    scenario = patch.scenario ?? scenario;
    for (const [id, name] of Object.entries(patch.widgets ?? {})) this.widgets.set(id, name);
    for (const [id, kind] of Object.entries(patch.kinds ?? {})) this.kinds.set(id, kind);
    for (const [id, color] of Object.entries(patch.colors ?? {})) this.colors.set(id, color);
    if (patch.widgetDelayMs !== undefined) this.widgetDelayMs = patch.widgetDelayMs;
    if (patch.answerBaggage !== undefined) this.answerBaggage = patch.answerBaggage;
    if (patch.redirectTo !== undefined) this.redirectTo = patch.redirectTo;
    for (const [id, refusal] of Object.entries(patch.refusedWidgets ?? {})) {
      if (refusal === null) {
        this.refusedWidgets.delete(id);
        continue;
      }
      widgetRefusal(refusal); // refuses a code or argument no refusal could carry
      this.refusedWidgets.set(id, refusal);
    }
    for (const [id, pages] of Object.entries(patch.parts ?? {})) this.parts.set(id, pages);
    if (patch.parts !== undefined || patch.pages !== undefined) this.revisionCounter += 1;
    if (patch.pages !== undefined) this.pages = patch.pages;
    if (patch.pageDelayMs !== undefined) this.pageDelayMs = patch.pageDelayMs;
    if (patch.ticks !== undefined) this.ticks = patch.ticks;
    if (patch.tickMs !== undefined) this.tickMs = patch.tickMs;
    if (patch.unavailable !== undefined) this.unavailable.count = patch.unavailable;
    if (patch.unauthenticated !== undefined) this.unauthenticated.count = patch.unauthenticated;
    if (patch.unauthenticatedAfterTick !== undefined) this.unauthenticatedAfterTick = patch.unauthenticatedAfterTick;
    if (patch.exhausted !== undefined) {
      throttled(patch.exhausted.retryAfterSeconds); // refuses a retry-after no throttle could name
      this.exhausted.count = patch.exhausted.count;
      this.admitted.count = patch.exhausted.after ?? 0;
      this.exhaustedRetryAfterSeconds = patch.exhausted.retryAfterSeconds;
    }
    if (patch.failing !== undefined) {
      failing(patch.failing); // refuses a count no script could spend
      this.failing.count = patch.failing;
    }
    if (patch.staleCsrf !== undefined) this.staleCsrf.count = patch.staleCsrf;
    if (patch.refuseUnprocessed !== undefined) this.unprocessed.owed = patch.refuseUnprocessed;
    if (patch.switchTo !== undefined) this.switchTo = patch.switchTo ?? undefined;
    if (patch.switchOnPage !== undefined) this.switchOnPage = patch.switchOnPage ?? undefined;
    if (patch.refreshTo !== undefined) this.refreshTo = patch.refreshTo ?? undefined;
    if (patch.expireAtPage !== undefined) {
      if (patch.expireAtPage !== null) expiring(patch.expireAtPage.page, patch.expireAtPage.count);
      this.expireAtPage = patch.expireAtPage ?? undefined;
    }
    if (patch.garble !== undefined) this.garble = patch.garble;
  }

  /** The sessions opened so far; each takes the next number as its id. */
  #sessions = 0;

  async #admit(rpc: DescMethodUnary | DescMethodServerStreaming, requestHeader: Headers, pageSize = 0): Promise<void> {
    const carried = requestHeader.get(SCENARIO_TOKEN_HEADER);
    if (carried !== null && carried !== this.#token) {
      // A closed scenario's late request is refused here, before any handler body runs: it is not
      // recorded, spends no script, and publishes no caller change.
      note("stray", { token: carried, cursor: requestHeader.get("bones-list-cache") ?? "" });
      throw new ConnectError("the scenario that sent this request is closed", Code.Aborted);
    }
    this.seen.push({
      method: `${rpc.parent.name}/${rpc.name}`,
      traceparent: requestHeader.get("traceparent") ?? "",
      baggage: requestHeader.get("baggage") ?? undefined,
      // `*` is what Node's fetch states when its caller names no language.
      acceptLanguage: requestHeader.get("accept-language")?.replace(/^\*$/, "") || undefined,
      clientSdk: requestHeader.get("x-client-sdk") || undefined,
      authorization: requestHeader.get("authorization") ?? "",
      timeoutMs: Number(requestHeader.get("connect-timeout-ms") ?? 0) || 0,
      listCache: requestHeader.get("bones-list-cache") ?? "",
      ifNoneMatch: requestHeader.get("if-none-match") ?? "",
      pageSize,
      cookie: requestHeader.get("cookie") ?? "",
      origin: requestHeader.get("origin") ?? "",
      csrf: requestHeader.get("x-csrf-token") ?? "",
    });
    if (this.refreshTo !== undefined) {
      const authorization = this.refreshTo;
      this.refreshTo = undefined;
      await changeCaller({ authorization });
    }
    if (spend(this.unauthenticated)) throw new ConnectError("the caller is not signed in", Code.Unauthenticated);
    if (spend(this.unavailable)) throw new ConnectError("the server is down", Code.Unavailable);
    if (!spend(this.admitted) && spend(this.exhausted)) throw throttled(this.exhaustedRetryAfterSeconds);
    if (spend(this.failing)) throw failing(this.failing.count);
    if (spend(this.staleCsrf)) throw new ConnectError("the CSRF token is stale", Code.PermissionDenied, { "x-csrf-token": "csrf-rotated" });
  }

  async #switchIfScripted(): Promise<void> {
    if (this.switchTo === undefined) return;
    const subject = this.switchTo;
    this.switchTo = undefined;
    await changeCaller({ subject });
  }

  /** Whether a first-page read carries the current revision's validator, so the answer is "not modified". */
  #unchanged(cursor: string, requestHeader: Headers): boolean {
    return cursor === "" && requestHeader.get("bones-list-cache") === "1" && requestHeader.get("if-none-match") === `"${this.revision}"`;
  }

  /**
   * Serves one configured page. The fixture publishes its pages itself: the cursor `cN` names page `N`
   * and the request's page size is recorded, not applied, so every list serves the same pages.
   */
  async #page<T>(pages: T[][], cursor: string, emitter: string, signal: AbortSignal): Promise<{ items: T[]; page: { nextCursor: string; revision: string } }> {
    const index = /^c(\d+)$/.exec(cursor)?.[1] === undefined ? 0 : Number(cursor.slice(1));
    if (this.switchOnPage?.index === index) {
      const { subject } = this.switchOnPage;
      this.switchOnPage = undefined;
      await changeCaller({ subject });
    }
    if (this.expireAtPage !== undefined && this.expireAtPage.page === index && this.expireAtPage.count > 0) {
      this.expireAtPage.count -= 1;
      const expired = new ConnectError("the cursor expired", Code.FailedPrecondition);
      expired.details.push({ type: "bones.v1.ErrorInfo", value: encodeErrorInfo({ code: "CURSOR_EXPIRED", emitter }) });
      throw expired;
    }
    if (this.pageDelayMs > 0) await delay(this.pageDelayMs, undefined, { signal });
    return {
      items: pages[index] ?? [],
      page: { nextCursor: index + 1 < pages.length ? `c${index + 1}` : "", revision: this.revision },
    };
  }

  async start(): Promise<void> {
    if (this.#server !== undefined) return;
    const { widgets, numbers, events, session } = contract();
    const handler = connectNodeAdapter({
      routes: (router) => {
        const openSession = method<DescMethodUnary>(session, "OpenSession");
        router.rpc(openSession, async (_request, context) => {
          await this.#admit(openSession, context.requestHeader);
          const opened = `s${++this.#sessions}`;
          context.responseHeader.set("set-cookie", `bw_session=${opened}; HttpOnly; SameSite=Lax; Path=/`);
          context.responseHeader.set("x-csrf-token", `csrf-${opened}`);
          return create(openSession.output, { session: opened } as never);
        });
        const whoAmI = method<DescMethodUnary>(session, "WhoAmI");
        router.rpc(whoAmI, async (_request, context) => {
          await this.#admit(whoAmI, context.requestHeader);
          const named = /(?:^|;\s*)bw_session=([^;]*)/.exec(context.requestHeader.get("cookie") ?? "")?.[1] ?? "";
          return create(whoAmI.output, { session: named } as never);
        });
        const getWidget = method<DescMethodUnary>(widgets, "GetWidget");
        router.rpc(getWidget, async (request, context) => {
          const asked = request as unknown as { id: string };
          const narrate = this.#narrator();
          const call = { method: "WidgetsService/GetWidget" };
          const abandoned = (): void => narrate("call-aborted", call);
          context.signal.addEventListener("abort", abandoned, { once: true });
          // A scripted refusal is answered after the delay, like any other answer.
          let refused: { reason: unknown } | undefined;
          try {
            await this.#admit(getWidget, context.requestHeader);
            await this.#switchIfScripted();
          } catch (reason) {
            refused = { reason };
          }
          if (this.widgetDelayMs > 0) await delay(this.widgetDelayMs, undefined, { signal: context.signal });
          context.signal.removeEventListener("abort", abandoned);
          if (refused !== undefined) throw refused.reason;
          narrate("call", call);
          const refusal = this.refusedWidgets.get(asked.id);
          if (refusal !== undefined) throw widgetRefusal(refusal);
          const name = this.widgets.get(asked.id);
          if (name === undefined) throw new ConnectError("no such widget", Code.NotFound);
          return create(getWidget.output, { widget: { id: asked.id, name, kind: this.kinds.get(asked.id) ?? "", color: this.colors.get(asked.id) ?? 0 } } as never);
        });
        const batch = method<DescMethodUnary>(widgets, "BatchGetWidgets");
        router.rpc(batch, async (request, context) => {
          const asked = request as unknown as { ids: string[] };
          await this.#admit(batch, context.requestHeader);
          await this.#switchIfScripted();
          const results = asked.ids.map((id) => {
            const name = this.widgets.get(id);
            return name === undefined
              ? { id, outcome: { case: "error", value: { code: "not_found", message: "no such widget" } } }
              : { id, outcome: { case: "item", value: { widget: { id, name } } } };
          });
          return create(batch.output, { results } as never);
        });
        const listParts = method<DescMethodUnary>(widgets, "ListWidgetParts");
        router.rpc(listParts, async (request, context) => {
          const asked = request as unknown as { widgetId: string; page?: { cursor: string; pageSize: number } };
          await this.#admit(listParts, context.requestHeader, asked.page?.pageSize ?? 0);
          if (!this.widgets.has(asked.widgetId)) throw new ConnectError("no such widget", Code.NotFound);
          const cursor = asked.page?.cursor ?? "";
          if (this.#unchanged(cursor, context.requestHeader)) {
            context.responseHeader.set("bones-not-modified", "1");
            return create(listParts.output);
          }
          const answer = await this.#page(this.parts.get(asked.widgetId) ?? [], cursor, "widgets", context.signal);
          return create(listParts.output, answer as never);
        });
        const list = method<DescMethodUnary>(numbers, "ListNoSideEffects");
        router.rpc(list, async (request, context) => {
          const narrate = this.#narrator();
          const page = (request as unknown as { page?: { cursor: string; pageSize: number } }).page;
          const cursor = page?.cursor ?? "";
          const began = performance.now();
          const asked = { cursor, listCache: context.requestHeader.get("bones-list-cache"), ifNoneMatch: context.requestHeader.get("if-none-match") };
          context.signal.addEventListener("abort", () => narrate("list-aborted",{ ...asked, ms: Math.round(performance.now() - began) }), { once: true });
          await this.#admit(list, context.requestHeader, page?.pageSize ?? 0);
          if (this.#unchanged(cursor, context.requestHeader)) {
            context.responseHeader.set("bones-not-modified", "1");
            narrate("list", { ...asked, answer: "not-modified", ms: Math.round(performance.now() - began) });
            return create(list.output);
          }
          const answer = await this.#page(this.pages, cursor, "numbers", context.signal);
          narrate("list",{ ...asked, answer: "page", items: answer.items.length, next: answer.page.nextCursor, revision: answer.page.revision, ms: Math.round(performance.now() - began) });
          return create(list.output, answer as never);
        });
        const watch = method<DescMethodServerStreaming>(events, "Watch");
        router.rpc(watch, (request, context) =>
          this.#ticks((request as unknown as { count: number }).count, context.requestHeader, watch, context.signal),
        );
      },
    });
    this.#handle = (request, answered) => {
      // The HTTP/2 compatibility response answers the calls this handler makes, so one type serves both.
      const response = answered as ServerResponse;
      const answer = preflight(request.method, request.headers.origin, request.headers["access-control-request-headers"]);
      if (answer !== undefined) {
        note("preflight", { origin: request.headers.origin, status: answer.status });
        response.writeHead(answer.status, answer.headers);
        response.end();
        return;
      }
      if (this.unprocessed.owed > 0 && "stream" in request) {
        this.unprocessed.owed -= 1;
        this.unprocessed.refused += 1;
        request.stream.close(http2.constants.NGHTTP2_REFUSED_STREAM);
        return;
      }
      for (const [name, value] of Object.entries(responseHeaders(request.headers.origin))) response.setHeader(name, value);
      if (this.answerBaggage !== undefined) response.setHeader("baggage", this.answerBaggage);
      if (this.redirectTo !== undefined) {
        response.writeHead(307, { location: `${this.redirectTo}${request.url}` });
        response.end();
        return;
      }
      if (this.garble && request.url?.startsWith("/contract.v1.NumbersService/")) {
        response.writeHead(200, { "content-type": request.headers["content-type"] ?? "application/proto" });
        response.end(Buffer.from([0xff, 0xff, 0xff]));
        return;
      }
      handler(request, response);
    };
    this.#server = new Listener(this.#handle);
    await new Promise<void>((resolve) => this.#server!.listen(0, "127.0.0.1", resolve));
  }

  /** The connections the other address accepted. */
  aliasConnections(): number {
    return this.#alias?.accepted ?? 0;
  }

  /** Opens a second loopback listener onto the same server; its base URL. */
  async startAlias(): Promise<string> {
    if (this.#server === undefined || this.#handle === undefined) throw new Error("the lane's server is not started");
    if (this.#alias !== undefined) throw new Error("the lane's server already has another address");
    const alias = new Listener(this.#handle);
    this.#alias = alias;
    await new Promise<void>((resolve) => alias.listen(0, "127.0.0.1", resolve));
    return `http://127.0.0.1:${(alias.address() as AddressInfo).port}`;
  }

  async *#ticks(count: number, requestHeader: Headers, watch: DescMethodServerStreaming, signal: AbortSignal): AsyncGenerator<MessageShape<DescMessage>> {
    const narrate = this.#narrator();
    const began = performance.now();
    const elapsed = (): number => Math.round(performance.now() - began);
    signal.addEventListener("abort", () => narrate("watch-aborted",{ ms: elapsed() }), { once: true });
    let sent = 0;
    try {
      await this.#admit(watch, requestHeader);
      for (let next = 0; next < count; next += 1) {
        await delay(this.tickMs);
        if (signal.aborted) return;
        if (this.unauthenticatedAfterTick && next === 1) throw new ConnectError("the caller is not signed in", Code.Unauthenticated);
        narrate("tick",{ sequence: next, ms: elapsed() });
        sent = next + 1;
        yield create(watch.output, { tick: { sequence: next } } as never);
      }
    } finally {
      narrate("watch-end",{ count, sent, aborted: signal.aborted, tickMs: this.tickMs, ms: elapsed() });
    }
  }
}

// --- the control endpoint and the caller-change channel ---

/** How long a response waits for the steps process to ack a change of the caller. */
const ACK_TIMEOUT_MS = 30_000;

const held = new Map<number, () => void>();
let nextEvent = 0;

/** Publishes a change of the caller to the steps process and resolves once it acked it. */
function changeCaller(change: { subject?: string; authorization?: string }): Promise<void> {
  const id = nextEvent;
  nextEvent += 1;
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => {
      held.delete(id);
      reject(new Error(`the steps process did not ack the caller change ${id}`));
    }, ACK_TIMEOUT_MS);
    held.set(id, () => {
      clearTimeout(timer);
      resolve();
    });
    process.stdout.write(`${JSON.stringify({ event: "caller", id, ...change })}\n`);
  });
}

function releaseHeld(): void {
  for (const release of held.values()) release();
  held.clear();
}

async function body(request: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

function controlServer(server: SdkCallServer): Server {
  const control: Server = createServer((request, response) => {
    void (async () => {
      const route = `${request.method} ${request.url}`;
      const reply = (status: number, value: unknown): void => {
        response.writeHead(status, { "content-type": "application/json" });
        response.end(JSON.stringify(value));
      };
      const refusal = refuse(request, (control.address() as AddressInfo).port);
      if (refusal !== undefined) {
        reply(refusal.status, { error: refusal.error });
        return;
      }
      try {
        const ack = /^POST \/ack\/(\d+)$/.exec(route);
        if (ack !== null) {
          const id = Number(ack[1]);
          held.get(id)?.();
          held.delete(id);
          reply(200, {});
        } else if (route === "POST /reset") {
          await server.reset();
          reply(200, {});
        } else if (route === "POST /configure") {
          server.configure(JSON.parse(await body(request)) as Patch);
          reply(200, {});
        } else if (route === "GET /seen") {
          reply(200, server.seen);
        } else if (route === "GET /unprocessed") {
          reply(200, { refused: server.unprocessed.refused });
        } else if (route === "POST /seen/clear") {
          server.seen.length = 0;
          reply(200, {});
        } else if (route === "GET /alias/connections") {
          reply(200, { accepted: server.aliasConnections() });
        } else if (route === "POST /alias") {
          reply(200, { url: await server.startAlias() });
        } else {
          reply(404, { error: `no control route ${route}` });
        }
      } catch (error) {
        reply(500, { error: String(error) });
      }
    })();
  });
  return control;
}

const server = new SdkCallServer();
await server.start();
const control = controlServer(server);
await new Promise<void>((resolve) => control.listen(0, "127.0.0.1", resolve));
process.stdout.write(
  `${JSON.stringify({ ready: true, url: server.url, control: `http://127.0.0.1:${(control.address() as AddressInfo).port}` })}\n`,
);
process.stdin.resume();
process.stdin.on("close", () => process.exit(0));

// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/features/sdk_runtime.feature`.
 *
 * The runtime is reached through its package entry alone. Every message the
 * Rust core hands it (`bones.sdk.v1.CallError`, `SpanStart`, `SpanEnd`) is
 * built here as protobuf bytes and read back from the bytes the runtime
 * answers. The only network traffic is the Node exchange's, to a loopback
 * server.
 */

import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { createServer, type Http2Server, type ServerHttp2Session, type ServerHttp2Stream } from "node:http2";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { inspect } from "node:util";

import { create, createFileRegistry, fromBinary, toBinary, type DescFile, type DescMessage, type Message, type MessageInitShape } from "@bufbuild/protobuf";
import {
  FieldDescriptorProto_Label,
  FieldDescriptorProto_Type,
  FileDescriptorSetSchema,
  file_google_protobuf_timestamp,
  timestampFromMs,
} from "@bufbuild/protobuf/wkt";
import { FORMAT_LOCALES } from "@brefwiz/api-bones-i18n";
import { After, Before, BeforeAll, Given, Then, When, World, type DataTable } from "@cucumber/cucumber";
import { ROOT_CONTEXT, SpanStatusCode, context, createContextKey, createTraceState, propagation, trace } from "@opentelemetry/api";
import type { Context, Span } from "@opentelemetry/api";
import { AsyncLocalStorageContextManager } from "@opentelemetry/context-async-hooks";
import { W3CTraceContextPropagator } from "@opentelemetry/core";
import { AlwaysOffSampler, BasicTracerProvider } from "@opentelemetry/sdk-trace-base";
import type { ReadableSpan } from "@opentelemetry/sdk-trace-base";
import {
  BonesError,
  FormatErrorOptionError,
  JsSpanSink,
  PageError,
  RUNTIME_BOUNDARY,
  callCtx,
  decodePage,
  hostOf,
  isCursorRejected,
  lazyOnce,
  mapCallError,
  makeErrorFormatter,
  sealRedacted,
  wasmInput,
  type CallCtx,
  type ErrorCatalog,
  type FormatErrorBinding,
  type FormattedError,
  type Page,
  type Redactions,
  type SdkClientIdentity,
  type SdkHost,
  type SdkSession,
} from "@brefwiz/api-bones-sdk-runtime";
import { echoFields, init } from "@brefwiz/api-bones-test-service-sdk";
import {
  CallErrorSchema,
  PageFailure_Kind,
  PageSchema,
  SpanEnd_Status,
  SpanEndSchema,
  SpanStart_Kind,
  SpanStartSchema,
  SpanStartedSchema,
} from "../generated/bones/sdk/v1/boundary_pb.js";
import type { ErrorArgSchema } from "../generated/bones/v1/errors_pb.js";

const CORPUS = new URL("../../features/fixtures/locale_catalogs/", import.meta.url);
const PLATFORM_CATALOGS = new URL("../../../api-bones-i18n/catalogs/errors/", import.meta.url);
const FEATURE = new URL("../../features/sdk_runtime.feature", import.meta.url);

async function jsonAt<T>(directory: URL, name: string): Promise<T> {
  return JSON.parse(await readFile(new URL(`${name}.json`, directory), "utf8")) as T;
}

/** The locales a directory holds a catalog file for; a `.sources.json` sidecar is no catalog. */
async function localesOf(directory: URL): Promise<string[]> {
  const names = await readdir(directory);
  const catalogs = names.filter((name) => name.endsWith(".json") && !name.endsWith(".sources.json"));
  return catalogs.map((name) => name.slice(0, -".json".length)).sort();
}

/** The locale column of every Examples table of one scenario outline of the feature file. */
async function exampleLocales(outline: string): Promise<string[]> {
  const lines = (await readFile(FEATURE, "utf8")).split("\n").map((line) => line.trim());
  const from = lines.indexOf(`Scenario Outline: ${outline}`);
  assert.ok(from >= 0, `no scenario outline named ${outline}`);
  const rest = lines.slice(from + 1);
  const end = rest.findIndex((line) => line.startsWith("Scenario"));
  const tables = (end < 0 ? rest : rest.slice(0, end)).filter((line) => line.startsWith("|"));
  const rows = tables.map((line) => line.split("|").slice(1, -1).map((cell) => cell.trim()));
  const column = rows[0]?.indexOf("locale") ?? -1;
  assert.ok(column >= 0, `the Examples of ${outline} have no locale column`);
  return [...new Set(rows.slice(1).map((row) => row[column] ?? ""))].sort();
}

/** The span interface carries no parent or name; the finished and recording span objects do. */
function readableOf(span: Span): Partial<ReadableSpan> {
  return span;
}

/**
 * OpenTelemetry's own AsyncLocalStorage manager, plus the context the latest
 * Given step made active. A step calls the runtime directly, outside any
 * `with` scope, and still sees that context; inside a scope the scope wins.
 */
class SteppedContextManager extends AsyncLocalStorageContextManager {
  #entered: Context = ROOT_CONTEXT;

  enter(entered: Context): void {
    this.#entered = entered;
  }

  reset(): void {
    this.#entered = ROOT_CONTEXT;
  }

  override active(): Context {
    const scoped = super.active();
    return scoped === ROOT_CONTEXT ? this.#entered : scoped;
  }
}

/** The runtime objects a Given hands over (`sink`, `list`, `lazy`) are read by the When that calls them. */
interface RuntimeWorld extends World {
  protoModule?: Record<string, unknown>;
  decodedPage?: Page<Message>;
  navigationHost?: ReturnType<typeof hostOf>;
  navigationReceived?: string[];
  callError?: CallErrorInit;
  rejection?: unknown;
  parsed?: unknown;
  error?: BonesError;
  formatted?: FormattedError;
  formatError?: ReturnType<typeof makeErrorFormatter>;
  span?: Span;
  sink?: JsSpanSink;
  startedUnder?: Map<string, unknown>;
  commandHost?: SdkHost;
  traceparent?: string | undefined;
  activeContext?: Context;
  abort?: AbortSignal;
  callContext?: CallCtx;
  counter?: { runs: number };
  start?: () => Promise<string>;
  firstRejected?: boolean;
  lazyResults?: string[];
  wasmDir?: string;
  wasmBytes?: Uint8Array;
  wasmInputResult?: URL | Uint8Array;
  refusal?: unknown;
  exampleLocales?: string[];
  identitySession?: SdkSession;
  host?: SdkHost;
  peerServer?: PeerServer;
  watchStream?: ServerHttp2Stream;
  watchEnd?: NodeJS.Timeout;
  watchProcess?: WatchProcess;
  corpusLocales?: string[];
  catalogLocales?: string[];
  claim?: Claim;
  claimBytes?: Uint8Array;
  echoed?: ReturnType<typeof echoFields>;
}

/** Names the runtime whose Intl data the expected texts were derived from, so a mismatch can be read against it. Diagnostic only. */
BeforeAll(function () {
  const { node, icu, cldr, tz } = process.versions;
  process.stderr.write(`sdk-runtime formatting runtime: node ${node} icu ${icu} cldr ${cldr} tz ${tz}\n`);
});

let lane = new SteppedContextManager();

/** Every scenario runs under OpenTelemetry's own context manager and W3C propagator, as a host registers them. */
Before({ tags: "@sdk-runtime" }, function () {
  lane = new SteppedContextManager().enable();
  context.setGlobalContextManager(lane);
  propagation.setGlobalPropagator(new W3CTraceContextPropagator());
});

After({ tags: "@sdk-runtime" }, async function (this: RuntimeWorld) {
  this.watchProcess?.child.kill("SIGKILL");
  clearTimeout(this.watchEnd);
  if (this.peerServer !== undefined) await closePeerServer(this.peerServer);
  if (this.wasmDir !== undefined) await rm(this.wasmDir, { recursive: true, force: true });
  lane.reset();
  context.disable();
  propagation.disable();
});

// --- errors ---

type CallErrorInit = MessageInitShape<typeof CallErrorSchema>;
type ErrorArgInit = MessageInitShape<typeof ErrorArgSchema>;

/** The `google.protobuf.Timestamp` of an RFC 3339 UTC instant, keeping nanosecond digits. */
function timestampOf(text: string): { seconds: bigint; nanos: number } {
  const match = /^(.*?)(?:\.(\d{1,9}))?Z$/.exec(text);
  assert.ok(match !== null, `not a UTC instant: ${text}`);
  const millis = Date.parse(`${match[1] ?? ""}Z`);
  assert.ok(!Number.isNaN(millis), `not a UTC instant: ${text}`);
  return { seconds: BigInt(Math.floor(millis / 1000)), nanos: Number((match[2] ?? "").padEnd(9, "0")) };
}

/** The `bones.v1.ErrorArg` a kind and a value stand for; a kind naming no member of the oneof gives an argument with none set. */
function errorArg(kind: string, value: string | number): ErrorArgInit {
  switch (kind) {
    case "string":
      return { value: { case: "string", value: String(value) } };
    case "int64":
      return { value: { case: "int64", value: BigInt(value) } };
    case "double":
      return { value: { case: "double", value: Number(value) } };
    case "timestamp":
      return { value: { case: "timestamp", value: timestampOf(String(value)) } };
    default:
      return {};
  }
}

/** The arguments a feature row writes as JSON, `{"<name>":{"kind":"<kind>","value":<value>}}`. */
function argsOfJson(json: string): Record<string, ErrorArgInit> {
  const written = JSON.parse(json) as Record<string, { kind: string; value: string | number }>;
  return Object.fromEntries(Object.entries(written).map(([name, { kind, value }]) => [name, errorArg(kind, value)]));
}

function callErrorOf(world: RuntimeWorld): CallErrorInit {
  assert.ok(world.callError !== undefined, "no call error given");
  return world.callError;
}

Given(
  "a call error with code {string} from emitter {string} of platform {string}, connect code {string} and message {string}",
  function (this: RuntimeWorld, code: string, emitter: string, platform: string, connectCode: string, message: string) {
    this.callError = { code, emitter, platform, connectCode, message };
  },
);

Given("the call error carries the arguments:", function (this: RuntimeWorld, table: DataTable) {
  const args: Record<string, ErrorArgInit> = {};
  for (const row of table.hashes()) args[row["name"] ?? ""] = errorArg(row["kind"] ?? "", row["value"] ?? "");
  this.callError = { ...callErrorOf(this), args };
});

Given("the call error names a wait of {int} ms", function (this: RuntimeWorld, millis: number) {
  const retryAfter = { seconds: BigInt(Math.floor(millis / 1000)), nanos: (millis % 1000) * 1_000_000 };
  this.callError = { ...callErrorOf(this), retryAfter };
});

Given(
  "the call error names a list failure of kind {string} after {int} pages and {int} items",
  function (this: RuntimeWorld, kind: string, pages: number, items: number) {
    const kinds: Record<string, PageFailure_Kind> = {
      cursor_invalid: PageFailure_Kind.CURSOR_INVALID,
      cursor_expired: PageFailure_Kind.CURSOR_EXPIRED,
      cursor_query_mismatch: PageFailure_Kind.CURSOR_QUERY_MISMATCH,
      rpc: PageFailure_Kind.RPC,
    };
    const page = { kind: kinds[kind] ?? PageFailure_Kind.UNSPECIFIED, deliveredPages: pages, deliveredItems: BigInt(items) };
    this.callError = { ...callErrorOf(this), page };
  },
);

Given("the host rejected a call with an Error saying {string}", function (this: RuntimeWorld, text: string) {
  this.rejection = new Error(text);
});

When("the call error is revived", function (this: RuntimeWorld) {
  const revived = mapCallError(toBinary(CallErrorSchema, create(CallErrorSchema, callErrorOf(this))));
  this.parsed = revived;
});

When("the host rejection is mapped", function (this: RuntimeWorld) {
  const mapped = mapCallError(this.rejection);
  this.parsed = mapped;
});

Then(
  "the result is a BonesError that is not a PageError, with code {string}, emitter {string}, platform {string}, connect code {string} and message {string}",
  function (this: RuntimeWorld, code: string, emitter: string, platform: string, connectCode: string, message: string) {
    const error = this.parsed;
    assert.ok(error instanceof BonesError);
    assert.ok(!(error instanceof PageError));
    assert.equal(error.code, code);
    assert.equal(error.emitter, emitter);
    assert.equal(error.platform, platform);
    assert.equal(error.connectCode, connectCode);
    assert.equal(error.message, message);
  },
);

Then("the error names a wait of {int} ms", function (this: RuntimeWorld, millis: number) {
  assert.ok(this.parsed instanceof BonesError, "no call error revived");
  assert.equal(this.parsed.retryAfterMs, millis);
});

Then("the error names no wait", function (this: RuntimeWorld) {
  assert.ok(this.parsed instanceof BonesError, "no call error revived");
  assert.equal(this.parsed.retryAfterMs, null);
});

Then(
  "the result is a PageError of kind {string} after {int} pages and {int} items",
  function (this: RuntimeWorld, kind: string, pages: number, items: number) {
    const error = this.parsed;
    assert.ok(error instanceof PageError, "not a PageError");
    assert.equal(error.kind, kind);
    assert.equal(error.deliveredPages, pages);
    assert.equal(error.deliveredItems, items);
  },
);

Then("the mapped value is the very Error the host rejected with, and no BonesError", function (this: RuntimeWorld) {
  assert.ok(this.rejection instanceof Error, "no host rejection given");
  assert.equal(this.parsed, this.rejection);
  assert.ok(!(this.parsed instanceof BonesError));
});

function describeArg(value: unknown): string {
  if (typeof value === "string") return `string ${value}`;
  if (typeof value === "bigint") return `bigint ${value.toString()}`;
  if (typeof value === "number") return `number ${String(value)}`;
  if (value instanceof Date) return `date ${value.toISOString()}`;
  return "unrecognised";
}

Then("argument {string} is revived as {string}", function (this: RuntimeWorld, name: string, revived: string) {
  assert.ok(this.parsed instanceof BonesError, "no call error revived");
  const args = this.parsed.args;
  const value = Object.prototype.hasOwnProperty.call(args, name) ? args[name] : undefined;
  assert.equal(value === undefined ? "dropped" : describeArg(value), revived);
});

Then("the cursor rejection check answers {string}", function (this: RuntimeWorld, answer: string) {
  assert.ok(this.parsed instanceof BonesError, "no call error revived");
  const rejected = isCursorRejected(this.parsed);
  assert.equal(String(rejected), answer);
});

// --- error formatting ---

Given(
  "an error {string} from emitter {string} of platform {string} with the typed arguments {string}",
  function (this: RuntimeWorld, code: string, emitter: string, platform: string, args: string) {
    const init: CallErrorInit = { code, emitter, platform, connectCode: "unknown", message: "refused", args: argsOfJson(args) };
    const error = mapCallError(toBinary(CallErrorSchema, create(CallErrorSchema, init)));
    assert.ok(error instanceof BonesError, "the call error was not revived");
    this.error = error;
  },
);

/** The binding the scenarios format through: it answers the pattern stored under the error's own key and negotiates nothing. */
function corpusBinding(messages: ErrorCatalog, tag: string): FormatErrorBinding {
  return {
    resolve_error: (error) => ({
      tag,
      formatTag: FORMAT_LOCALES[tag]?.format ?? tag,
      pluralTag: FORMAT_LOCALES[tag]?.plural ?? tag,
      titlePattern: messages[`${error.emitter}.errors.${error.code}.title`] ?? "",
      args: error.args,
    }),
  };
}

Given("the corpus pattern for locale {string} is answered", async function (this: RuntimeWorld, locale: string) {
  this.formatError = makeErrorFormatter(corpusBinding(await jsonAt<ErrorCatalog>(CORPUS, locale), locale));
});

When("the error is formatted for locale {string}", function (this: RuntimeWorld, locale: string) {
  assert.ok(this.error !== undefined, "no error given");
  const formatted = this.formatError(this.error, locale);
  this.formatted = formatted;
});

When("the error is formatted for locale {string} in the time zone {string}", function (this: RuntimeWorld, locale: string, timeZone: string) {
  assert.ok(this.error !== undefined, "no error given");
  const formatted = this.formatError(this.error, locale, { timeZone });
  this.formatted = formatted;
});

When("the error is formatted for locale {string} in the unknown time zone {string}", function (this: RuntimeWorld, locale: string, timeZone: string) {
  assert.ok(this.error !== undefined, "no error given");
  try {
    const formatted = this.formatError(this.error, locale, { timeZone });
    this.formatted = formatted;
  } catch (refusal) {
    this.refusal = refusal;
  }
});

/** Zs other than the plain space, and Cf: characters a reader cannot tell apart, so a row writes them as an escape. */
const INVISIBLE = /[\p{Zs}\p{Cf}]/u;
const ESCAPE = /\\u\{([0-9A-F]{1,6})\}/g;

Then("the formatted text is {string}", function (this: RuntimeWorld, text: string) {
  for (const character of text) {
    assert.ok(character === " " || !INVISIBLE.test(character), `the expected text holds the invisible character U+${character.codePointAt(0)?.toString(16).toUpperCase()}; write it as an escape`);
  }
  const expected = text.replace(ESCAPE, (_, hex: string) => String.fromCodePoint(parseInt(hex, 16)));
  assert.equal(this.formatted?.text, expected);
});

Then(
  "the time zone is refused as {string} with rule {string} and message {string}",
  function (this: RuntimeWorld, name: string, rule: string, message: string) {
    const refusal = this.refusal;
    assert.ok(refusal instanceof FormatErrorOptionError, "the time zone was not refused");
    assert.equal(refusal.name, name);
    assert.equal(refusal.rule, rule);
    assert.equal(refusal.message, message);
  },
);

// --- locale coverage ---

Given("the locales of the examples of the scenario outline {string}", async function (this: RuntimeWorld, outline: string) {
  this.exampleLocales = await exampleLocales(outline);
});

Given("the locales of the corpus files", async function (this: RuntimeWorld) {
  this.corpusLocales = await localesOf(CORPUS);
});

Given("the locales of the platform catalog files", async function (this: RuntimeWorld) {
  this.catalogLocales = await localesOf(PLATFORM_CATALOGS);
});

Then("the locales of the examples, the corpus files and the platform catalog files are the same set", function (this: RuntimeWorld) {
  assert.deepEqual(this.exampleLocales, this.catalogLocales);
  assert.deepEqual(this.corpusLocales, this.catalogLocales);
});

// --- call context ---

/** Makes a remote span the active context of the steps that follow, and returns that context. */
function activate(traceId: string, spanId: string, traceState?: string): Context {
  const entered = trace.setSpanContext(ROOT_CONTEXT, {
    traceId,
    spanId,
    traceFlags: 1,
    isRemote: true,
    ...(traceState === undefined ? {} : { traceState: createTraceState(traceState) }),
  });
  lane.enter(entered);
  return entered;
}

Given("no trace is active", function () {
  assert.equal(trace.getSpanContext(context.active()), undefined);
});

Given("a remote span with trace id {string} and span id {string} is active", function (this: RuntimeWorld, traceId: string, spanId: string) {
  const entered = activate(traceId, spanId);
  this.activeContext = entered;
});

Given(
  "a remote span with trace id {string}, span id {string} and trace state {string} is active",
  function (this: RuntimeWorld, traceId: string, spanId: string, traceState: string) {
    const entered = activate(traceId, spanId, traceState);
    this.activeContext = entered;
  },
);

Given("the caller holds an abort signal", function (this: RuntimeWorld) {
  this.abort = new AbortController().signal;
});

When("the call context is requested", function (this: RuntimeWorld) {
  const callContext = callCtx(this.abort);
  this.callContext = callContext;
});

Then("the call context holds the traceparent {string}", function (this: RuntimeWorld, traceparent: string) {
  assert.equal(this.callContext?.traceparent, traceparent);
});

Then("the call context holds the tracestate {string}", function (this: RuntimeWorld, tracestate: string) {
  assert.equal(this.callContext?.tracestate, tracestate);
});

Then("the call context holds the caller's abort signal", function (this: RuntimeWorld) {
  assert.ok(this.abort !== undefined);
  assert.equal(this.callContext?.signal, this.abort);
});

Then("the call context holds nothing", function (this: RuntimeWorld) {
  assert.deepEqual(this.callContext, {});
});

// --- spans ---

Given("spans are recorded by an OpenTelemetry tracer", function (this: RuntimeWorld) {
  const provider = new BasicTracerProvider();
  this.sink = new JsSpanSink(provider.getTracer("sdk-runtime-contract"));
});

Given("spans are sampled out", function (this: RuntimeWorld) {
  const provider = new BasicTracerProvider({ sampler: new AlwaysOffSampler() });
  this.sink = new JsSpanSink(provider.getTracer("sdk-runtime-contract"));
});

/** The context value naming the command a host is made for, or a poll runs under. */
const COMMAND = createContextKey("sdk-runtime-contract.command");

Given("spans are recorded with the command each one starts under", function (this: RuntimeWorld) {
  const startedUnder = new Map<string, unknown>();
  const provider = new BasicTracerProvider({
    spanProcessors: [
      {
        onStart: (span) => void startedUnder.set(span.spanContext().spanId, context.active().getValue(COMMAND)),
        onEnd: () => {},
        forceFlush: () => Promise.resolve(),
        shutdown: () => Promise.resolve(),
      },
    ],
  });
  this.startedUnder = startedUnder;
  this.sink = new JsSpanSink(provider.getTracer("sdk-runtime-contract"));
});

Given("a host is made under the command {string}", function (this: RuntimeWorld, command: string) {
  const sink = this.sink;
  assert.ok(sink !== undefined, "spans are not recorded");
  lane.enter(ROOT_CONTEXT.setValue(COMMAND, command));
  this.commandHost = hostOf({ credential: "anonymous" }, sink);
});

When("the core starts the client span {string} through that host under the command {string}", function (this: RuntimeWorld, name: string, command: string) {
  assert.ok(this.commandHost !== undefined, "no host is made");
  lane.enter(ROOT_CONTEXT.setValue(COMMAND, command));
  const started = this.commandHost.start(startBytes(name));
  const traceparent = traceparentOf(started);
  this.traceparent = traceparent;
});

Then("the start answered a span that started under the command {string}", function (this: RuntimeWorld, command: string) {
  assert.equal(this.startedUnder?.get(this.traceparent?.split("-")[2] ?? ""), command);
});

type SpanStartExtras = Pick<MessageInitShape<typeof SpanStartSchema>, "parent" | "tracestate" | "attributes">;

/** The `bones.sdk.v1.SpanStart` bytes the core reports, as the sink takes them. */
function startBytes(name: string, extras: SpanStartExtras = {}): Uint8Array {
  return toBinary(SpanStartSchema, create(SpanStartSchema, { name, startTime: timestampFromMs(Date.now()), kind: SpanStart_Kind.CLIENT, ...extras }));
}

/** What the sink answered at a start: the traceparent of the open span, or none when the span is not recording. */
function traceparentOf(answer: Uint8Array): string | undefined {
  const started = fromBinary(SpanStartedSchema, answer);
  return started.recording ? started.traceparent : undefined;
}

const END_STATUS: Record<string, SpanEnd_Status> = { ok: SpanEnd_Status.OK, error: SpanEnd_Status.ERROR, unset: SpanEnd_Status.UNSET };

/** The `bones.sdk.v1.SpanEnd` bytes the core reports, as the sink takes them. */
function endBytes(traceparent: string, status: string, attributes?: Record<string, number>): Uint8Array {
  const recorded = Object.entries(attributes ?? {}).map(([name, value]) => [name, { value: { case: "int64" as const, value: BigInt(value) } }] as const);
  return toBinary(
    SpanEndSchema,
    create(SpanEndSchema, {
      traceparent,
      endTime: timestampFromMs(Date.now()),
      status: END_STATUS[status] ?? SpanEnd_Status.UNSPECIFIED,
      ...(status === "error" ? { error: "unavailable SERVICE_UNAVAILABLE" } : {}),
      attributes: Object.fromEntries(recorded),
    }),
  );
}

/** Makes the started span the world's current one when it is recording. */
function adoptStarted(world: RuntimeWorld, answer: Uint8Array): void {
  const traceparent = traceparentOf(answer);
  world.traceparent = traceparent;
  world.span = traceparent === undefined || world.sink === undefined ? undefined : world.sink.lookup(traceparent);
}

function opened(span: Span | undefined): Span {
  assert.ok(span !== undefined, "no open span for the traceparent");
  return span;
}

When("the core starts the client span {string}", function (this: RuntimeWorld, name: string) {
  assert.ok(this.sink !== undefined, "spans are not recorded");
  const started = this.sink.start(startBytes(name));
  const traceparent = traceparentOf(started);
  this.traceparent = traceparent;
  this.span = traceparent === undefined ? undefined : this.sink.lookup(traceparent);
});

When("the core starts the client span {string} under the parent {string}", function (this: RuntimeWorld, name: string, parent: string) {
  assert.ok(this.sink !== undefined, "spans are not recorded");
  const started = this.sink.start(startBytes(name, { parent }));
  adoptStarted(this, started);
});

When(
  "the core starts the client span {string} under the parent {string} with the trace state {string}",
  function (this: RuntimeWorld, name: string, parent: string, tracestate: string) {
    assert.ok(this.sink !== undefined, "spans are not recorded");
    const started = this.sink.start(startBytes(name, { parent, tracestate }));
    adoptStarted(this, started);
  },
);

Given("a client span {string} is open", function (this: RuntimeWorld, name: string) {
  assert.ok(this.sink !== undefined, "spans are not recorded");
  const started = this.sink.start(startBytes(name));
  adoptStarted(this, started);
  assert.notEqual(this.traceparent, undefined, "the span was not recording");
});

Given(
  "a client span {string} is open with the attribute {string} set to {int}",
  function (this: RuntimeWorld, name: string, attribute: string, value: number) {
    const attributes = { [attribute]: { value: { case: "int64" as const, value: BigInt(value) } } };
    assert.ok(this.sink !== undefined, "spans are not recorded");
    const started = this.sink.start(startBytes(name, { attributes }));
    adoptStarted(this, started);
    assert.notEqual(this.traceparent, undefined, "the span was not recording");
  },
);

Then("the start answered the traceparent of a span that is still open", function (this: RuntimeWorld) {
  const traceparent = this.traceparent;
  assert.ok(traceparent !== undefined && /^00-[0-9a-f]{32}-[0-9a-f]{16}-[0-9a-f]{2}$/.test(traceparent), `not a traceparent: ${String(traceparent)}`);
  assert.ok(this.sink !== undefined, "spans are not recorded");
  const own = opened(this.sink.lookup(traceparent)).spanContext();
  assert.equal(traceparent, `00-${own.traceId}-${own.spanId}-${own.traceFlags.toString(16).padStart(2, "0")}`);
  assert.equal(readableOf(opened(this.span)).ended, false);
});

Then("the start answered that the span is not recording", function (this: RuntimeWorld) {
  assert.equal(this.traceparent, undefined);
  assert.equal(this.span, undefined);
});

Then("the started span is a new root outside the active trace", function (this: RuntimeWorld) {
  assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
  const open = opened(this.sink.lookup(this.traceparent));
  assert.equal(readableOf(open).parentSpanContext, undefined);
  const active = this.activeContext === undefined ? undefined : trace.getSpanContext(this.activeContext);
  assert.ok(active !== undefined, "no trace is active");
  assert.notEqual(open.spanContext().traceId, active.traceId);
});

Then(
  "the started span joins the trace {string} as a child of the span {string}",
  function (this: RuntimeWorld, traceId: string, parentSpanId: string) {
    assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
    const open = opened(this.sink.lookup(this.traceparent));
    assert.ok(this.traceparent.startsWith(`00-${traceId}-`), `the returned traceparent is outside the trace: ${this.traceparent}`);
    assert.equal(open.spanContext().traceId, traceId);
    assert.equal(readableOf(open).parentSpanContext?.spanId, parentSpanId);
    assert.notEqual(open.spanContext().spanId, parentSpanId);
  },
);

Then("the started span carries the trace state {string}", function (this: RuntimeWorld, traceState: string) {
  assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
  const open = opened(this.sink.lookup(this.traceparent));
  assert.equal(open.spanContext().traceState?.serialize(), traceState);
});

Then("the client span {string} is still open", function (this: RuntimeWorld, name: string) {
  assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
  const open = opened(this.sink.lookup(this.traceparent));
  assert.equal(readableOf(open).name, name);
});

When("the core ends the span with status {string}", function (this: RuntimeWorld, status: string) {
  assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
  this.sink.end(endBytes(this.traceparent, status));
});

When(
  "the core ends the span with status {string} and the attribute {string} set to {int}",
  function (this: RuntimeWorld, status: string, attribute: string, value: number) {
    assert.ok(this.sink !== undefined && this.traceparent !== undefined, "no span started");
    this.sink.end(endBytes(this.traceparent, status, { [attribute]: value }));
  },
);

When("the core ends a span named by the unknown traceparent {string}", function (this: RuntimeWorld, traceparent: string) {
  assert.ok(this.sink !== undefined, "spans are not recorded");
  this.sink.end(endBytes(traceparent, "ok"));
});

/** The span the start returned, read as the recorded span once the core has ended it. */
function endedSpan(world: RuntimeWorld, name: string): Partial<ReadableSpan> {
  assert.ok(world.span !== undefined, "no span started");
  const recorded = readableOf(world.span);
  assert.equal(recorded.name, name);
  assert.equal(recorded.ended, true, `the span ${name} has not ended`);
  return recorded;
}

Then("the finished span {string} has status {string}", function (this: RuntimeWorld, name: string, recordedStatus: string) {
  const code = endedSpan(this, name).status?.code;
  assert.equal(code === undefined ? undefined : SpanStatusCode[code], recordedStatus);
});

Then("the finished span {string} has the status message {string}", function (this: RuntimeWorld, name: string, message: string) {
  assert.equal(endedSpan(this, name).status?.message, message);
});

Then(
  "the finished span {string} has the attribute {string} set to {int}",
  function (this: RuntimeWorld, name: string, attribute: string, value: number) {
    assert.equal(endedSpan(this, name).attributes?.[attribute], value);
  },
);

Then("no span has finished", function (this: RuntimeWorld) {
  assert.equal(readableOf(opened(this.span)).ended, false);
});

// --- lazy start ---

/** A start that counts its runs and, when told to, fails its first run. */
function countedStart(counter: { runs: number }, failFirst: boolean): () => Promise<string> {
  return async () => {
    counter.runs += 1;
    await Promise.resolve();
    if (failFirst && counter.runs === 1) throw new Error("the first start failed");
    return "started";
  };
}

/** Asks one lazy start `times` times together and gathers what each caller received. */
function askConcurrently<T>(lazy: () => Promise<T>, times: number): Promise<T[]> {
  return Promise.all(Array.from({ length: times }, () => lazy()));
}

Given("a start that counts how often it runs", function (this: RuntimeWorld) {
  const counter = { runs: 0 };
  this.counter = counter;
  this.start = countedStart(counter, false);
});

When("the lazy start is called {int} times at once", async function (this: RuntimeWorld, times: number) {
  assert.ok(this.start !== undefined, "no start given");
  const results = await askConcurrently(lazyOnce(this.start), times);
  this.lazyResults = results;
});

Given("a start that fails its first run", function (this: RuntimeWorld) {
  const counter = { runs: 0 };
  this.counter = counter;
  this.start = countedStart(counter, true);
});

When("the lazy start is called twice in turn", async function (this: RuntimeWorld) {
  assert.ok(this.start !== undefined, "no start given");
  const lazy = lazyOnce(this.start);
  await assert.rejects(lazy(), /the first start failed/);
  this.firstRejected = true;
  this.lazyResults = [await lazy()];
});

Then(
  "the start ran twice, the first call was rejected and the second received {string}",
  function (this: RuntimeWorld, result: string) {
    assert.equal(this.counter?.runs, 2);
    assert.equal(this.firstRejected, true);
    assert.deepEqual(this.lazyResults, [result]);
  },
);

Then("the start ran once and every call received its one result", function (this: RuntimeWorld) {
  assert.equal(this.counter?.runs, 1);
  assert.deepEqual(this.lazyResults, ["started", "started", "started"]);
});

// --- boundary ---

/** PEM members the runtime hands on unread; the core is what parses them. */
const identityPems = { chainPem: "chain", keyPem: "key", trustPem: "trust" };

Given(
  "a session whose client identity expects the server {string} or {string}",
  function (this: RuntimeWorld, first: string, second: string) {
    const clientIdentity: SdkClientIdentity = { ...identityPems, peerSpiffeIds: [first, second] };
    this.identitySession = { credential: "anonymous", clientIdentity };
  },
);

Given("a session whose server trust names no server ID", function (this: RuntimeWorld) {
  this.identitySession = { credential: "anonymous", serverTrust: { trustPem: identityPems.trustPem } };
});

Then("the host states the server trust with an undefined server ID", function (this: RuntimeWorld) {
  assert.deepStrictEqual(this.host?.clientIdentity, { trustPem: identityPems.trustPem, serverSpiffeId: undefined });
});

When("the host of that session is built", function (this: RuntimeWorld) {
  assert.ok(this.identitySession !== undefined, "no session given");
  const host = hostOf(this.identitySession, new JsSpanSink());
  this.host = host;
});

Then(
  "the host carries the client identity expecting {string} or {string}",
  function (this: RuntimeWorld, first: string, second: string) {
    assert.deepEqual(this.host?.clientIdentity, { ...identityPems, peerSpiffeIds: [first, second] });
  },
);

Then("the runtime boundary is {int}", function (this: RuntimeWorld, boundary: number) {
  assert.equal(RUNTIME_BOUNDARY, boundary);
});

// --- exchange peer sets ---

/** A loopback h2c server with the sessions it accepted and the requests it answered. */
interface PeerServer {
  server: Http2Server;
  port: number;
  sessions: ServerHttp2Session[];
  requests: number;
}

/** The function the runtime installs for the core to send each request through. */
type InstalledExchange = ((request: object) => Promise<{ status: number; body: ReadableStream<Uint8Array> }>) & {
  keysPeers: unknown;
  release(owner: string): void;
};

const PEER_OWNER = "sdk-runtime-peer-sets";

/** The installed exchange, found in its global slot by the peer-set keying it declares. */
function installedExchange(): InstalledExchange {
  const slots = Object.getOwnPropertySymbols(globalThis).map((slot) => (globalThis as unknown as Record<symbol, unknown>)[slot]);
  const found = slots.find((value): value is InstalledExchange => typeof value === "function" && "keysPeers" in value);
  assert.ok(found !== undefined, "no exchange that keys sessions by peer set is installed");
  return found;
}

async function closePeerServer({ server, sessions }: PeerServer): Promise<void> {
  installedExchange().release(PEER_OWNER);
  for (const session of sessions) session.destroy();
  await new Promise<void>((resolve) => server.close(() => resolve()));
}

Given("a server that counts the sessions it accepts", async function (this: RuntimeWorld) {
  const server = createServer();
  const peerServer: PeerServer = { server, port: 0, sessions: [], requests: 0 };
  server.on("session", (session) => peerServer.sessions.push(session));
  server.on("stream", (stream) => {
    peerServer.requests += 1;
    stream.respond({ ":status": 200 });
    stream.end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address !== null && typeof address === "object", "the server has no port");
  peerServer.port = address.port;
  this.peerServer = peerServer;
});

When(
  "the installed exchange sends it requests of one owner pinned to {string}, then {string}, then {string}",
  async function (this: RuntimeWorld, first: string, second: string, third: string) {
    assert.ok(this.peerServer !== undefined, "no server given");
    const { port } = this.peerServer;
    const exchange = installedExchange();
    for (const peer of [first, second, third]) {
      const response = await exchange({
        connect: { tcp: { host: "127.0.0.1", port, servername: "127.0.0.1", tls: null } },
        owner: PEER_OWNER,
        generation: 0,
        method: "POST",
        path: "/",
        headers: [],
        body: new Uint8Array(),
        signal: new AbortController().signal,
        peerAdmissible: null,
        destinationAdmissible: null,
        peers: [peer],
        background: false,
      });
      assert.equal(response.status, 200);
      await new Response(response.body).arrayBuffer();
    }
  },
);

Then("the server answered {int} requests over {int} sessions", function (this: RuntimeWorld, requests: number, sessions: number) {
  assert.deepEqual(
    { requests: this.peerServer?.requests, sessions: this.peerServer?.sessions.length },
    { requests, sessions },
  );
});

// --- background and foreground watches ---

/** A Node process of its own reading a watch, and how it ended once it has. */
interface WatchProcess {
  child: ChildProcess;
  exited: Promise<number | NodeJS.Signals | null>;
  output: { stdout: string; stderr: string };
}

/** `promise`, or `late` once `millis` have passed. */
async function within<T, L>(millis: number, promise: Promise<T>, late: L): Promise<T | L> {
  const timer = new AbortController();
  try {
    return await Promise.race([promise, delay(millis, late, { signal: timer.signal })]);
  } finally {
    timer.abort();
  }
}

/**
 * Starts a Node process that reads the first message of a watch through the
 * installed exchange and leaves the next read pending. An interval holds the
 * process until that read is pending, so afterwards the watch is its only open
 * work. Resolves once the process says so.
 */
async function readWatch(world: RuntimeWorld, background: boolean): Promise<void> {
  assert.ok(world.peerServer !== undefined, "no server given");
  const request = {
    connect: { tcp: { host: "127.0.0.1", port: world.peerServer.port, servername: "127.0.0.1", tls: null } },
    owner: PEER_OWNER,
    generation: 0,
    method: "POST",
    path: "/",
    headers: [],
    peerAdmissible: null,
    destinationAdmissible: null,
    peers: [],
    background,
  };
  const program = `
    await import("@brefwiz/api-bones-sdk-runtime");
    const exchange = Object.getOwnPropertySymbols(globalThis)
      .map((slot) => globalThis[slot])
      .find((value) => typeof value === "function" && "keysPeers" in value);
    const hold = setInterval(() => {}, 1000);
    const response = await exchange({ ...${JSON.stringify(request)}, body: new Uint8Array(), signal: new AbortController().signal });
    const reader = response.body.getReader();
    const first = await reader.read();
    if (first.done) throw new Error("the watch ended before its first message");
    void reader.read();
    process.stdout.write("reading\\n");
    clearInterval(hold);
  `;
  const child = spawn(process.execPath, ["--import", "tsx", "--input-type=module", "--eval", program], {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
    stdio: ["ignore", "pipe", "pipe"],
  });
  const output = { stdout: "", stderr: "" };
  const exited = new Promise<number | NodeJS.Signals | null>((resolve) => child.once("close", (code, signal) => resolve(code ?? signal)));
  world.watchProcess = { child, exited, output };
  const reading = new Promise<"reading">((resolve) => {
    child.stdout.on("data", (chunk: Buffer) => {
      output.stdout += chunk.toString();
      if (output.stdout.includes("reading\n")) resolve("reading");
    });
  });
  child.stderr.on("data", (chunk: Buffer) => (output.stderr += chunk.toString()));
  const first = await within(30_000, Promise.race([reading, exited]), "silent");
  assert.ok(output.stdout.includes("reading\n"), `the process never read the watch (${first}): ${output.stderr}`);
}

/** How long after its one message the ending server keeps a watch open. */
const WATCH_ENDS_AFTER_MS = 3_000;

/** A server that sends a watch one message, then ends it `endsAfter` milliseconds later, or never. */
async function serveWatch(world: RuntimeWorld, endsAfter?: number): Promise<void> {
  const server = createServer();
  const peerServer: PeerServer = { server, port: 0, sessions: [], requests: 0 };
  server.on("session", (session) => {
    peerServer.sessions.push(session);
    session.on("error", () => undefined);
  });
  server.on("stream", (stream) => {
    peerServer.requests += 1;
    world.watchStream = stream;
    stream.on("error", () => undefined);
    stream.respond({ ":status": 200 });
    stream.write("first");
    if (endsAfter !== undefined) world.watchEnd = setTimeout(() => stream.end(), endsAfter);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address !== null && typeof address === "object", "the server has no port");
  peerServer.port = address.port;
  world.peerServer = peerServer;
}

Given("a server that sends a watch one message and keeps it open", async function (this: RuntimeWorld) {
  await serveWatch(this);
});

Given("a server that sends a watch one message and ends it 3 seconds later", async function (this: RuntimeWorld) {
  await serveWatch(this, WATCH_ENDS_AFTER_MS);
});

/** Whether the server's own side ended the watch. Node also ends a stream whose reader went away, and marks it aborted. */
function serverEndedWatch(world: RuntimeWorld): boolean {
  assert.ok(world.watchStream !== undefined, "the server received no watch");
  return world.watchStream.writableEnded && !world.watchStream.aborted;
}

When("a Node process is left reading a background watch of that server", { timeout: 40_000 }, async function (this: RuntimeWorld) {
  await readWatch(this, true);
});

When("a Node process is left reading a foreground watch of that server", { timeout: 40_000 }, async function (this: RuntimeWorld) {
  await readWatch(this, false);
});

Then("the Node process exits by itself while the server still keeps the watch open", { timeout: 15_000 }, async function (this: RuntimeWorld) {
  assert.ok(this.watchProcess !== undefined, "no process is reading");
  const ended = await within(10_000, this.watchProcess.exited, "still running");
  assert.equal(ended, 0, `the process ended ${ended}: ${this.watchProcess.output.stderr}`);
  assert.equal(this.peerServer?.requests, 1);
  assert.equal(serverEndedWatch(this), false, "the server ended the watch");
});

Then("the Node process is still running while the server keeps the watch open", async function (this: RuntimeWorld) {
  assert.ok(this.watchProcess !== undefined, "no process is reading");
  const ended = await within(1_000, this.watchProcess.exited, "still running");
  assert.equal(ended, "still running", `the process ended ${ended}: ${this.watchProcess.output.stderr}`);
  assert.equal(this.watchStream?.writableEnded, false, "the server ended the watch");
});

Then("the Node process exits by itself after the server has ended the watch", { timeout: 15_000 }, async function (this: RuntimeWorld) {
  assert.ok(this.watchProcess !== undefined, "no process is reading");
  const ended = await within(10_000, this.watchProcess.exited, "still running");
  assert.equal(ended, 0, `the process ended ${ended}: ${this.watchProcess.output.stderr}`);
  assert.equal(serverEndedWatch(this), true, "the server never ended the watch");
});

// --- wasm loader input ---

Given("a wasm module file on disk", async function (this: RuntimeWorld) {
  this.wasmDir = await mkdtemp(join(tmpdir(), "sdk-runtime-wasm-"));
  this.wasmBytes = Uint8Array.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
  await writeFile(join(this.wasmDir, "module.wasm"), this.wasmBytes);
});

When("the loader input is requested for that file", async function (this: RuntimeWorld) {
  if (this.wasmDir === undefined) throw new Error("no wasm file given");
  const input = await wasmInput(pathToFileURL(join(this.wasmDir, "module.wasm")));
  this.wasmInputResult = input;
});

Then("the loader input is the bytes of the file", function (this: RuntimeWorld) {
  const input = this.wasmInputResult;
  assert.ok(input instanceof Uint8Array, "the input is not bytes");
  assert.deepEqual(Array.from(input), Array.from(this.wasmBytes ?? []));
});

// --- redaction ---

function claimField(name: string, number: number, type: FieldDescriptorProto_Type, typeName?: string) {
  return { name, number, type, typeName, label: FieldDescriptorProto_Label.OPTIONAL };
}

/** A claim as a wrapper answers it: a bearer token, and a nested basis holding a digest. */
const claimRegistry = createFileRegistry(
  create(FileDescriptorSetSchema, {
    file: [
      file_google_protobuf_timestamp.proto,
      {
        name: "claim.proto",
        package: "runtime.v1",
        syntax: "proto3",
        dependency: ["google/protobuf/timestamp.proto"],
        messageType: [
          { name: "Basis", field: [claimField("digest", 1, FieldDescriptorProto_Type.BYTES)] },
          {
            name: "Claim",
            field: [
              claimField("run_token", 1, FieldDescriptorProto_Type.STRING),
              claimField("automation_id", 2, FieldDescriptorProto_Type.STRING),
              claimField("basis", 3, FieldDescriptorProto_Type.MESSAGE, ".runtime.v1.Basis"),
              claimField("uses", 4, FieldDescriptorProto_Type.UINT64),
              claimField("expires", 5, FieldDescriptorProto_Type.MESSAGE, ".google.protobuf.Timestamp"),
            ],
          },
        ],
      },
    ],
  }),
);

const claimSchema = claimRegistry.getMessage("runtime.v1.Claim")!;

/** The table a generated wrapper holds for the claim. */
const claimRedactions: Redactions = {
  "runtime.v1.Basis": { redacted: [{ name: "digest" }] },
  "runtime.v1.Claim": { redacted: [{ name: "runToken" }], nested: [{ name: "basis" }] },
};

type Claim = Message & { runToken: string; automationId: string; basis: { digest: Uint8Array } };

function bytesOf(list: string): Uint8Array {
  return Uint8Array.from(list.split(",").map(Number));
}

function answeredClaim(world: RuntimeWorld): Claim {
  assert.ok(world.claim !== undefined, "no claim answered");
  return world.claim;
}

function printsOf(value: unknown): string[] {
  return [JSON.stringify(value), inspect(value, { depth: null })];
}

Given(
  "an answered claim with the run token {string}, the digest bytes {string} and the automation id {string}",
  function (this: RuntimeWorld, runToken: string, digest: string, automationId: string) {
    const sent = create(claimSchema, { runToken, automationId, basis: { digest: bytesOf(digest) } });
    this.claimBytes = toBinary(claimSchema, sent);
    this.claim = fromBinary(claimSchema, this.claimBytes) as Claim;
  },
);

When("the answer is sealed with the redaction table of its type", function (this: RuntimeWorld) {
  this.claim = sealRedacted(claimRedactions, answeredClaim(this));
});

When("the answer is sealed with a redaction table that omits its run token", function (this: RuntimeWorld) {
  const omitting: Redactions = {
    ...claimRedactions,
    "runtime.v1.Claim": { ...claimRedactions["runtime.v1.Claim"], redacted: [{ name: "runToken", omit: true }] },
  };
  this.claim = sealRedacted(omitting, answeredClaim(this));
});

Then("neither its JSON nor its inspect output names {string}", function (this: RuntimeWorld, member: string) {
  for (const out of printsOf(answeredClaim(this))) {
    assert.ok(out.includes("automation-7") && !out.includes(member), out);
  }
});

Then("its JSON and its inspect output show {string} and {string}", function (this: RuntimeWorld, first: string, second: string) {
  for (const out of printsOf(answeredClaim(this))) {
    assert.ok(out.includes(first) && out.includes(second), out);
  }
});

Then("neither output shows {string} or {string}", function (this: RuntimeWorld, first: string, second: string) {
  for (const out of printsOf(answeredClaim(this))) {
    assert.ok(!out.includes(first) && !out.includes(second), out);
  }
});

Then(
  "the JSON and the inspect output of its nested basis show {string} and neither shows {string}",
  function (this: RuntimeWorld, shown: string, hidden: string) {
    for (const out of printsOf(answeredClaim(this).basis)) {
      assert.ok(out.includes(shown) && !out.includes(hidden), out);
    }
  },
);

When(
  "the test service's generated wrapper echoes the name {string} with the note {string}",
  async function (this: RuntimeWorld, name: string, note: string) {
    await init();
    this.echoed = echoFields(name, 7, true, 2.5, -42n, note, -3, 9007199254740993n);
  },
);

Then(
  "the echoed answer's JSON and inspect output show {string} and {string} and never {string}",
  function (this: RuntimeWorld, first: string, second: string, hidden: string) {
    assert.ok(this.echoed !== undefined, "nothing echoed");
    for (const out of printsOf(this.echoed)) {
      assert.ok(out.includes(first) && out.includes(second) && !out.includes(hidden), out);
    }
  },
);

Then("the caller still reads the echoed note {string}", function (this: RuntimeWorld, note: string) {
  assert.equal(this.echoed?.note, note);
});

Then("the claim still reads the run token {string} and the digest bytes {string}", function (this: RuntimeWorld, runToken: string, digest: string) {
  assert.equal(answeredClaim(this).runToken, runToken);
  assert.deepEqual(Array.from(answeredClaim(this).basis.digest), Array.from(bytesOf(digest)));
});

Then("the claim encodes to the bytes it encoded to before it was sealed", function (this: RuntimeWorld) {
  assert.deepEqual(toBinary(claimSchema, answeredClaim(this)), this.claimBytes);
});

Given(
  "an answered claim carrying the use count {string} and expiring at {string} seconds",
  function (this: RuntimeWorld, uses: string, seconds: string) {
    const sent = create(claimSchema, { uses: BigInt(uses), expires: { seconds: BigInt(seconds) } });
    this.claim = fromBinary(claimSchema, toBinary(claimSchema, sent)) as Claim;
  },
);

Then(
  "its JSON writes the use count {string} and the expiry seconds {string} as strings",
  function (this: RuntimeWorld, uses: string, seconds: string) {
    const written = JSON.parse(JSON.stringify(answeredClaim(this))) as { uses: unknown; expires: { seconds: unknown } };
    assert.equal(written.uses, uses);
    assert.equal(written.expires.seconds, seconds);
  },
);

When("a client's host is built from a session that names no navigation", function (this: RuntimeWorld) {
  const host = hostOf({ credential: "anonymous" }, new JsSpanSink());
  this.navigationHost = host;
});

When("a client's host is built from a session whose navigation records addresses", function (this: RuntimeWorld) {
  const received: string[] = [];
  const session = { credential: "anonymous" as const, hostIo: { navigate: (href: string) => void received.push(href) } };
  this.navigationReceived = received;
  const host = hostOf(session, new JsSpanSink());
  this.navigationHost = host;
});

When("the core asks that host to navigate to {string}", function (this: RuntimeWorld, href: string) {
  assert.ok(this.navigationHost?.navigate, "the host offers the core a navigation");
  this.navigationHost.navigate(href);
});

Then("the host offers the core no navigation", function (this: RuntimeWorld) {
  assert.ok(this.navigationHost !== undefined, "no host built");
  assert.equal(this.navigationHost.navigate, null);
});

Then("the session's navigation received {string}", function (this: RuntimeWorld, href: string) {
  assert.equal(typeof this.navigationHost?.navigate, "function");
  assert.deepEqual(this.navigationReceived, [href]);
});

When("a page of one {string} is decoded with the schema the runtime serves at {string}", async function (this: RuntimeWorld, message: string, module: string) {
  this.protoModule = await import(`@brefwiz/api-bones-sdk-runtime/${module}`);
  const schema = this.protoModule?.[`${message.slice(message.lastIndexOf(".") + 1)}Schema`] as DescMessage;
  const delivered = toBinary(PageSchema, create(PageSchema, { items: [toBinary(schema, create(schema))] }));
  const page = decodePage(delivered, schema);
  this.decodedPage = page;
});

Then("the decoded item is a {string} described in {string}", function (this: RuntimeWorld, message: string, file: string) {
  assert.equal(this.decodedPage?.items[0]?.$typeName, message);
  const descriptor = Object.entries(this.protoModule ?? {}).find(([name]) => name.startsWith("file_"))?.[1] as DescFile | undefined;
  assert.equal(descriptor?.proto.name, file);
});

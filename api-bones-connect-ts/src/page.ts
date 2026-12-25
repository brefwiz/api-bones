// SPDX-License-Identifier: MIT
import { getExtension, type DescMessage, type DescMethod, type DescService } from "@bufbuild/protobuf";
import type { BatchedClient } from "./batch.js";
import { Code, ConnectError, type CallOptions, type Client } from "@connectrpc/connect";
import type { ListCall, Page, PagedList, PageErrorKind, PageOptions, Total } from "@brefwiz/api-bones-sdk-runtime";
import { trace, SpanKind, SpanStatusCode, type Span } from "@opentelemetry/api";
import { BonesError } from "./error-info.js";
import { assertSupportedPolicySchema, indexGeneratedPolicy, type GeneratedMethodPolicyDocument, type GeneratedPagingPolicy } from "./policy.js";
import { RevisionCache } from "./revision-cache.js";
import { descriptorBinding } from "./platform-client.js";
import { activeLocale } from "./locale.js";
import { sourceUnanswered } from "./batch-primitives.js";
import { Total_Kind, type PageRequest, type PageResponse } from "./generated/bones/v1/pagination_pb.js";
import { list_stream_of } from "./generated/bones/v1/annotations_pb.js";

/** Generated discovery must account for every descriptor-shaped list. */
export class PagingPolicyError extends Error {
  override name = "PagingPolicyError";
  constructor(readonly method: string) {
    super(`missing paging policy for ${method}`);
  }
}

/** Canonical paging shape shared with the generated policy: a page request in, a page response and exactly one repeated field out. */
export function hasPagingShape(method: DescMethod): boolean {
  if (method.methodKind !== "unary" && (method.methodKind !== "server_streaming" || method.proto.options === undefined || getExtension(method.proto.options, list_stream_of) === "")) return false;
  const messageType = (field: DescMethod["input"]["fields"][number], name: string) =>
    (field.fieldKind === "message" || (field.fieldKind === "list" && field.listKind === "message")) && field.message.typeName === name;
  return method.input.fields.some(field => messageType(field, "bones.v1.PageRequest")) &&
    method.output.fields.some(field => messageType(field, "bones.v1.PageResponse")) &&
    method.output.fields.filter(field => field.fieldKind === "list").length === 1;
}

export type { ListCall, PagedList, Page, PageErrorKind, PageOptions, Total };
export class PageError extends BonesError {
  override name = "PageError";
  readonly kind: PageErrorKind;
  constructor(cause: ConnectError, readonly deliveredPages: number, readonly deliveredItems: number) {
    super(cause);
    this.kind = this.code === "CURSOR_INVALID" ? "cursor_invalid" : this.code === "CURSOR_EXPIRED" ? "cursor_expired" : this.code === "CURSOR_QUERY_MISMATCH" ? "cursor_query_mismatch" : "rpc";
  }
}
export function isCursorRejected(error: unknown): boolean {
  return error instanceof PageError && error.kind !== "rpc";
}

/** Lazily map each item of a list call; page metadata, cache flags and the iteration span pass through unchanged. */
export function mapListCall<T, U>(call: ListCall<T>, f: (item: T) => U): ListCall<U> {
  const mapPage = (page: Page<T>): Page<U> => ({ ...page, items: page.items.map((item) => f(item)) });
  return {
    get span() { return call.span; },
    async *pages() { for await (const page of call.pages()) yield mapPage(page); },
    async *items() { for await (const item of call.items()) yield f(item); },
    async collectAll() { return (await call.collectAll()).map((item) => f(item)); },
    async firstPage() { return mapPage(await call.firstPage()); },
    withPrefetch: (pages) => mapListCall(call.withPrefetch(pages), f),
    resumeAt: (from) => mapListCall(call.resumeAt(from), f),
    cancel: () => call.cancel(),
  };
}

export type PageFetch = (request: Record<string, unknown>, options: CallOptions) => Promise<unknown>;
export interface ListConfig<T> {
  method: string;
  paging: GeneratedPagingPolicy;
  /** Message type of one list item, for charging held pages by encoded size; scalar items need none. */
  itemSchema?: DescMessage;
  cache?: RevisionCache;
  initialPage?: Page<T>;
  nextCursor?: string;
}

function canonical(value: unknown): string {
  if (typeof value === "bigint") return JSON.stringify({ bigint: String(value) });
  if (value instanceof Uint8Array) return JSON.stringify({ bytes: Array.from(value) });
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (typeof value === "object" && value !== null) {
    const object = value as Record<string, unknown>;
    return `{${Object.keys(object).filter((key) => object[key] !== undefined && key !== "$typeName").sort().map((key) => `${JSON.stringify(key)}:${canonical(object[key])}`).join(",")}}`;
  }
  return JSON.stringify(value) ?? "null";
}
async function requestHash(request: Record<string, unknown>): Promise<string> {
  const bytes = new TextEncoder().encode(canonical(request));
  return Array.from(new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", bytes)), (byte) => byte.toString(16).padStart(2, "0")).join("");
}
function record(value: unknown): Record<string, unknown> {
  if (typeof value !== "object" || value === null) throw new ConnectError("invalid list response", Code.Internal);
  return value as Record<string, unknown>;
}

/** State shared by every list over one walk, so `withPrefetch` keeps the cursor and the cancellation. */
interface Walk {
  /** The cursor `resumeAt` named; absent = the request's own. */
  from?: string;
  started: boolean;
  readonly abandoned: AbortController;
}

/** Bind one generated unary method; transport owns retry policy. */
export function listCall<T>(fetchPage: PageFetch, request: Record<string, unknown>, config: ListConfig<T>, options: PageOptions = {}): ListCall<T> {
  return walkList(fetchPage, request, config, options, { started: false, abandoned: new AbortController() });
}
function walkList<T>(fetchPage: PageFetch, request: Record<string, unknown>, config: ListConfig<T>, options: PageOptions, walk: Walk): ListCall<T> {
  let activeSpan: Span | undefined;
  async function* iterate(prefetch: 0 | 1, retain: boolean): AsyncGenerator<Page<T>> {
    walk.started = true;
    const controller = new AbortController();
    const abort = () => controller.abort(options.signal?.reason);
    const abandon = () => controller.abort();
    options.signal?.addEventListener("abort", abort, { once: true });
    walk.abandoned.signal.addEventListener("abort", abandon, { once: true });
    if (options.signal?.aborted) abort();
    if (walk.abandoned.signal.aborted) abandon();
    const started = performance.now();
    const span = trace.getTracer("@brefwiz/api-bones-connect").startSpan("bones.list", { kind: SpanKind.CLIENT, attributes: { "rpc.method": config.method } });
    activeSpan = span;
    let count = 0, itemCount = 0, hits = 0, modifiedHits = 0;
    let ended = false;
    let failed = false;
    let prefetched = false;
    let firstBatchMs: number | undefined;
    let pending: Promise<{ value?: unknown; error?: unknown; notModified: boolean }> | undefined;
    const pageField = config.paging.requestPageField;
    const inputPage = record(request[pageField] ?? {});
    const pageSize = options.pageSize ?? inputPage.pageSize;
    const basePage = { ...inputPage, cursor: "", pageSize: pageSize ?? 0 };
    const base = { ...request, [pageField]: basePage };
    let key: string | undefined;
    const start = walk.from ?? String(inputPage.cursor ?? "");
    const cache = options.cache === "bypass" || config.initialPage || start ? undefined : config.cache;
    let hash = "";
    // A source that cannot answer ends the walk as `unavailable` and drops the
    // cache the caller held; only a different caller reads as a changed identity.
    const resolveKey = (): string | undefined => {
      try { return cache?.key(config.method, hash); }
      catch (error) {
        cache?.clear();
        throw error instanceof ConnectError ? error : sourceUnanswered();
      }
    };
    const identityCurrent = () => key !== undefined && resolveKey() === key;
    const delivered = (page: Page<T>) => {
      count++;
      if (count === 1 && config.paging.kind === "stream") {
        firstBatchMs = performance.now() - started;
        span.setAttribute("bones.list.time_to_first_batch_ms", firstBatchMs);
      }
      itemCount += page.items.length;
      if (itemCount > 0 && !firstItem) {
        firstItem = true;
        firstItemMs = performance.now() - started;
        span.setAttribute("bones.list.time_to_first_item_ms", firstItemMs);
      }
    };
    let firstItem = false;
    let firstItemMs: number | undefined;
    const fetch = (cursor: string, revision?: string) => {
      let notModified = false;
      const headers = new Headers();
      if (cache) headers.set("bones-list-cache", "1");
      if (revision) headers.set("if-none-match", `"${revision}"`);
      return Promise.resolve().then(() => {
        if (controller.signal.aborted) throw new ConnectError("list cancelled", Code.Canceled);
        return fetchPage({ ...base, [pageField]: { ...basePage, cursor } }, {
          signal: controller.signal, headers,
          onHeader(header) { notModified = header.get("bones-not-modified") === "1"; },
        });
      }).then((value) => ({ value, notModified }), (error: unknown) => ({ error, notModified }));
    };
    try {
      const ahead = prefetch >= 1 ? 1 : 0;
      // Pages read in one locale are never replayed into a walk in another.
      const locale = activeLocale();
      hash = `${await requestHash(base)}:${locale ?? ""}`;
      key = resolveKey();
      const cached = key ? cache?.replay<T>(key) : undefined;
      if (key) cache?.begin(key);
      // A held first page and its next cursor do not apply to a list resumed elsewhere.
      let cursor = walk.from || (config.nextCursor ?? start);
      let seed = walk.from ? undefined : config.initialPage;
      if (!seed) pending = fetch(cursor, cached?.[0]?.revision);
      for (;;) {
        if (controller.signal.aborted) throw new ConnectError("list cancelled", Code.Canceled);
        let page: Page<T>;
        if (seed) { page = { ...seed, hasNext: cursor !== "" }; seed = undefined; }
        else {
          if (prefetched) { hits++; prefetched = false; }
          const response = await pending!;
          pending = undefined;
          if (key && !identityCurrent()) throw new ConnectError("list cache identity changed", Code.Unauthenticated);
          if (response.error !== undefined) throw response.error;
          if (response.notModified) {
            if (count !== 0 || !cached || !identityCurrent()) throw new ConnectError("not-modified without a replayable list", Code.Internal);
            modifiedHits++;
            for (const original of cached) {
              if (controller.signal.aborted) throw new ConnectError("list cancelled", Code.Canceled);
              if (!identityCurrent()) throw new ConnectError("list cache identity changed", Code.Unauthenticated);
              page = { ...original, fromCache: true };
              if (key && retain) cache?.keep(key, page, original === cached[cached.length - 1], config.itemSchema);
              delivered(page);
              yield page;
            }
            ended = true;
            return;
          }
          const responseValue = record(response.value);
          const metadata = record(responseValue[config.paging.pageField] ?? {});
          const values = responseValue[config.paging.itemField];
          if (!Array.isArray(values)) throw new ConnectError("list response has no items", Code.Internal);
          const total = metadata.total === undefined ? undefined : record(metadata.total);
          page = {
            items: values as T[], revision: String(metadata.revision ?? ""), fromCache: false, hasNext: String(metadata.nextCursor ?? "") !== "",
            ...(total && (total.kind === Total_Kind.ESTIMATE || total.kind === Total_Kind.EXACT) ? { total: { value: BigInt(total.value as bigint), kind: total.kind === Total_Kind.ESTIMATE ? "estimate" as const : "exact" as const } } : {}),
          };
          cursor = String(metadata.nextCursor ?? "");
        }
        if (key && retain && identityCurrent() && activeLocale() === locale) cache?.keep(key, page, cursor === "", config.itemSchema);
        if (cursor && ahead) { pending = fetch(cursor); prefetched = true; }
        delivered(page);
        yield page;
        if (!cursor) { ended = true; return; }
        if (!pending) pending = fetch(cursor);
      }
    } catch (reason) {
      const cause = ConnectError.from(reason);
      failed = cause.code !== Code.Canceled;
      if (cause.code === Code.Unauthenticated) config.cache?.clear();
      span.setStatus({ code: SpanStatusCode.ERROR, message: cause.message });
      throw new PageError(cause, count, itemCount);
    } finally {
      controller.abort();
      options.signal?.removeEventListener("abort", abort);
      walk.abandoned.signal.removeEventListener("abort", abandon);
      const attributes = {
        "rpc.method": config.method,
        "bones.list.pages": count,
        "bones.list.prefetch_hits": hits,
        "bones.list.not_modified_hits": modifiedHits,
        "bones.list.cancelled": !ended && !failed,
        ...(firstItemMs === undefined ? {} : { "bones.list.time_to_first_item_ms": firstItemMs }),
        ...(firstBatchMs === undefined ? {} : { "bones.list.time_to_first_batch_ms": firstBatchMs }),
        ...(ended ? { "bones.list.time_to_full_list_ms": performance.now() - started } : {}),
      };
      span.setAttributes(attributes);
      span.addEvent("bones.list", attributes);
      console.info(JSON.stringify({ target: "bones.list", ...attributes }));
      span.end();
      activeSpan = undefined;
    }
  }
  const list: ListCall<T> = {
    get span() { return activeSpan; },
    pages: () => iterate(options.prefetch ?? 1, true),
    async *items() {
      let deliveredPages = 0;
      let deliveredItems = 0;
      for await (const page of iterate(options.prefetch ?? 1, false)) {
        deliveredPages++;
        for (const item of page.items) {
          if (options.signal?.aborted || walk.abandoned.signal.aborted) {
            throw new PageError(new ConnectError("list cancelled", Code.Canceled), deliveredPages, deliveredItems);
          }
          yield item;
          deliveredItems++;
        }
      }
    },
    async collectAll() {
      const all: T[] = [];
      for await (const item of list.items()) all.push(item);
      return all;
    },
    async firstPage() {
      for await (const page of iterate(0, true)) return page;
      throw new PageError(new ConnectError("list returned no page", Code.Internal), 0, 0);
    },
    withPrefetch: (pages) => walkList(fetchPage, request, config, { ...options, prefetch: pages }, walk),
    resumeAt(from) {
      if (!walk.started) walk.from = from;
      return list;
    },
    cancel: () => walk.abandoned.abort(),
  };
  return list;
}
export function pages<T>(fetchPage: PageFetch, request: Record<string, unknown>, config: ListConfig<T>, options?: PageOptions): AsyncIterable<Page<T>> {
  return listCall(fetchPage, request, config, options).pages();
}
export function items<T>(fetchPage: PageFetch, request: Record<string, unknown>, config: ListConfig<T>, options?: PageOptions): AsyncIterable<T> {
  return listCall(fetchPage, request, config, options).items();
}

// A message's own fields: `$typeName` and the optional `$unknown` array are not
// items, and an optional field must not widen the item with `undefined`.
type MessageField<R> = Exclude<keyof R, `$${string}`>;
type ListItem<R> = { [K in MessageField<R>]: NonNullable<R[K]> extends readonly (infer T)[] ? T : never }[MessageField<R>];
type ListField<R> = { [K in MessageField<R>]: NonNullable<R[K]> extends readonly unknown[] ? K : never }[MessageField<R>];
type IsSingle<K, All = K> = [K] extends [never] ? false : K extends unknown ? [All] extends [K] ? true : false : false;
type Carries<M, Field> = Extract<M[keyof M], Field> extends never ? false : true;
/** The type form of {@link hasPagingShape}. */
type HasPage<R, O> = Carries<R, PageRequest> extends true ? Carries<O, PageResponse> extends true ? IsSingle<ListField<O>> : false : false;
export type PagedClient<S extends DescService, C = Client<S>> = {
  [K in keyof C]: C[K] extends (request: infer R, ...args: never[]) => Promise<infer O>
    ? HasPage<R, O> extends true ? (request: R, options?: PageOptions) => ListCall<ListItem<O>> : C[K]
    : C[K] extends (request: infer R, ...args: never[]) => AsyncIterable<infer O>
      ? HasPage<R, O> extends true ? (request: R, options?: PageOptions) => ListCall<ListItem<O>> : C[K]
      : C[K];
};
export function pagedClient<S extends DescService, C extends Client<S> | BatchedClient<S> = Client<S>>(client: C, policy: GeneratedMethodPolicyDocument, cache?: RevisionCache): PagedClient<S, C> {
  assertSupportedPolicySchema(policy);
  const { service } = descriptorBinding(client);
  const policies = indexGeneratedPolicy(policy);
  for (const method of service.methods) {
    const rpc = `/${service.typeName}/${method.name}`;
    if (hasPagingShape(method) && !policies.get(rpc)?.paging) throw new PagingPolicyError(rpc);
  }
  const wrapped = { ...client } as Record<string, unknown>;
  for (const method of policies.values()) {
    if (!method.paging || !method.rpc.startsWith(`/${service.typeName}/`)) continue;
    const name = method.rpc.slice(method.rpc.lastIndexOf("/") + 1);
    const localName = name.charAt(0).toLowerCase() + name.slice(1);
    const original = wrapped[localName];
    const itemField = service.methods.find((candidate) => candidate.name === name)?.output.fields.find((field) => field.localName === method.paging!.itemField);
    const itemSchema = itemField?.fieldKind === "list" && itemField.listKind === "message" ? itemField.message : undefined;
    if (typeof original !== "function") throw new Error(`missing list method ${method.rpc}`);
    wrapped[localName] = (request: Record<string, unknown>, options?: PageOptions) => {
      let stream: AsyncIterator<unknown> | undefined;
      const fetchPage: PageFetch = method.paging!.kind === "unary"
        ? (input, callOptions) => original.call(client, input, callOptions)
        : async (input, callOptions) => {
          const open = () => {
            const source = original.call(client, input, callOptions) as AsyncIterable<unknown>;
            stream = source[Symbol.asyncIterator]();
          };
          if (!stream) open();
          let next = await stream!.next();
          if (next.done) {
            // A finite stream cut resumes from the last delivered batch cursor.
            open();
            next = await stream!.next();
          }
          if (next.done) throw new ConnectError("list stream ended without a batch", Code.Internal);
          return next.value;
        };
      return listCall(fetchPage, request, { method: method.rpc, paging: method.paging!, itemSchema, cache }, method.paging!.kind === "stream" ? { ...options, cache: "bypass" } : options);
    };
  }
  return wrapped as PagedClient<S, C>;
}

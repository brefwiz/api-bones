// SPDX-License-Identifier: MIT
// Runs the list adapter api-bones-sdk-gen writes for TypeScript over a scripted walk. The module
// under test is the generator's golden file, which wrapper_ts_golden.rs holds equal to what the
// emitter writes. It imports only types, so it loads from outside this package.
import { copyFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { BasicTracerProvider } from "@opentelemetry/sdk-trace-base";
import { Int32ValueSchema, timestampNow } from "@bufbuild/protobuf/wkt";
import { SpanStart_Kind } from "../src/generated/bones/sdk/v1/boundary_pb.js";
import { JsSpanSink, decodePage, mapCallError, type ListCall, type Page } from "../src/index.js";
import { Rejection } from "./handle-double.js";
import { pageBytes, refusal, spanStartBytes, startedOf } from "./wire.js";

interface GeneratedPages {
  listCall<T>(source: {
    readonly walk: ScriptedWalk;
    readonly prefetch: number | undefined;
    decodePage(delivered: Uint8Array): Page<T>;
    mapError(rejection: unknown): unknown;
    readonly sink: JsSpanSink;
  }): ListCall<T>;
}

const goldenFile = fileURLToPath(new URL("../../api-bones-sdk-gen/tests/fixtures/wrapper-ts/pages.ts.golden", import.meta.url));
// The golden carries no `.ts` suffix, so it is loaded from a copy that does.
const golden = join(mkdtempSync(join(tmpdir(), "generated-pages-")), "pages.ts");
copyFileSync(goldenFile, golden);
const { listCall } = (await import(/* @vite-ignore */ golden)) as GeneratedPages;

/** The walk of one list, delivering the script in order and then its end. It counts `leave()`. */
class ScriptedWalk {
  leaves = 0;
  #script: Array<Uint8Array | Rejection>;
  #read = false;

  constructor(
    script: ReadonlyArray<Uint8Array | Rejection>,
    private readonly traceparent?: string,
  ) {
    this.#script = [...script];
  }

  async next(): Promise<Uint8Array | undefined> {
    this.#read = true;
    const head = this.#script.shift();
    if (head instanceof Rejection) throw head.wire;
    return head;
  }

  async firstPage(): Promise<Uint8Array> {
    throw new Error("unscripted firstPage()");
  }

  setPrefetch(): void {}

  readonly resumed: string[] = [];

  resumeAt(cursor: string): void {
    this.resumed.push(cursor);
  }

  cancel(): void {}

  leave(): void {
    this.leaves += 1;
  }

  /** As the core: there is no span before the first read. */
  span(): string | undefined {
    return this.#read ? this.traceparent : undefined;
  }
}

function numbersOver(walk: ScriptedWalk, sink = new JsSpanSink()): ListCall<number> {
  return listCall<number>({
    walk,
    prefetch: undefined,
    decodePage: (delivered) => {
      const page = decodePage(delivered, Int32ValueSchema);
      return { ...page, items: page.items.map((item) => item.value) };
    },
    mapError: mapCallError,
    sink,
  });
}

const undecodable = new Uint8Array([0xff]);
const ended = { done: true, value: undefined };

describe("the generated TypeScript list adapter", () => {
  it("forwards resumeAt to its walk and answers the same list", () => {
    const walk = new ScriptedWalk([]);
    const list = numbersOver(walk);
    expect(list.resumeAt("c2")).toBe(list);
    expect(walk.resumed).toEqual(["c2"]);
  });

  it("reads past an empty page and resolves the walk's iteration span through the sink", async () => {
    const sink = new JsSpanSink(new BasicTracerProvider().getTracer("generated-pages-test"));
    const { traceparent } = startedOf(sink.start(spanStartBytes({ name: "iteration", startTime: timestampNow(), kind: SpanStart_Kind.INTERNAL })));
    const call = numbersOver(new ScriptedWalk([pageBytes([], true), pageBytes([4], false)], traceparent), sink);
    expect(call.span).toBeUndefined();
    const items: number[] = [];
    for await (const item of call.items()) items.push(item);
    expect(items).toEqual([4]);
    expect(traceparent).not.toBe("");
    expect(call.span).toBe(sink.lookup(traceparent));
    expect(call.span).toBeDefined();
  });

  it("drops the buffered items of items() once it is returned", async () => {
    const walk = new ScriptedWalk([pageBytes([1, 2], true), pageBytes([3, 4], true), pageBytes([5], false)]);
    const items = numbersOver(walk).items()[Symbol.asyncIterator]();
    expect((await items.next()).value).toBe(1);
    await items.return?.();
    expect(await items.next()).toEqual(ended);
    expect(walk.leaves).toBe(1);
  });

  it("leaves the walk exactly once when a page of pages() does not decode", async () => {
    const walk = new ScriptedWalk([undecodable, pageBytes([1], false)]);
    const pages = numbersOver(walk).pages()[Symbol.asyncIterator]();
    await expect(pages.next()).rejects.toBeInstanceOf(Error);
    expect(walk.leaves).toBe(1);
    expect(await pages.next()).toEqual(ended);
    await pages.return?.();
    expect(walk.leaves).toBe(1);
  });

  it("leaves the walk exactly once when a page of items() does not decode", async () => {
    const walk = new ScriptedWalk([pageBytes([1], true), undecodable]);
    const seen: number[] = [];
    const read = async (): Promise<void> => {
      for await (const item of numbersOver(walk).items()) seen.push(item);
    };
    await expect(read()).rejects.toBeInstanceOf(Error);
    expect(seen).toEqual([1]);
    expect(walk.leaves).toBe(1);
  });

  it("does not leave the walk when a read is refused HANDLE_BUSY: the pending read owns it", async () => {
    const busy = new Rejection(refusal("bones", "HANDLE_BUSY", "PRECONDITION_FAILED", "failed_precondition", "busy"));
    const walk = new ScriptedWalk([busy, pageBytes([1], true)]);
    const pages = numbersOver(walk).pages()[Symbol.asyncIterator]();
    await expect(pages.next()).rejects.toMatchObject({ code: "HANDLE_BUSY" });
    expect(walk.leaves).toBe(0);
    expect((await pages.next()).value?.items).toEqual([1]);
    await pages.return?.();
    expect(walk.leaves).toBe(1);
  });
});

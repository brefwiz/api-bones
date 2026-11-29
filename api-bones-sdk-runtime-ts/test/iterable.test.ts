// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";
import { PageFailure_Kind } from "../src/generated/bones/sdk/v1/boundary_pb.js";
import { PageError, iterableOf, mapCallError, type BonesError, type ErrorMapper, type Handle } from "../src/index.js";
import { HandleDouble, Rejection } from "./handle-double.js";
import { callErrorBytes, numberBytes, numberOf, refusal } from "./wire.js";

/** One walk of the sequence over `handle`. */
function walkOf(handle: HandleDouble, mapError?: ErrorMapper): AsyncIterator<number> {
  return iterableOf(() => handle, numberOf, mapError)[Symbol.asyncIterator]();
}

describe("iterableOf cancels the handle exactly once", () => {
  it("when the handle rejects, handing the mapped error to the consumer", async () => {
    const handle = new HandleDouble([new Rejection(refusal("example", "GRANT_MISSING", "FORBIDDEN", "permission_denied", "denied"))]);
    const walk = walkOf(handle, mapCallError);
    const failure: unknown = await walk.next().catch((error: unknown) => error);
    expect(failure).toMatchObject({ code: "GRANT_MISSING", connectCode: "permission_denied" });
    await walk.return?.();
    expect(handle.cancels).toBe(1);
  });

  it("when two next() calls overlap, the second is refused as busy", async () => {
    const handle = new HandleDouble([]);
    const walk = walkOf(handle, mapCallError);
    const [first, second] = await Promise.allSettled([walk.next(), walk.next()]);
    expect(first).toEqual({ status: "fulfilled", value: { done: true, value: undefined } });
    expect(second.status).toBe("rejected");
    const refusal = second.status === "rejected" ? (second.reason as BonesError) : undefined;
    expect([refusal?.emitter, refusal?.code, refusal?.platform, refusal?.connectCode]).toEqual([
      "bones",
      "PRECONDITION_FAILED",
      "PRECONDITION_FAILED",
      "failed_precondition",
    ]);
    expect(refusal?.message).toBe("handle busy: next() called while a previous next() is pending");
    expect(handle.cancels).toBe(1);
  });

  it("keeps the handle open when next() is refused as HANDLE_BUSY", async () => {
    const handle = new HandleDouble([new Rejection(refusal("bones", "HANDLE_BUSY", "PRECONDITION_FAILED", "failed_precondition", "busy"))]);
    const walk = walkOf(handle, mapCallError);
    await expect(walk.next()).rejects.toMatchObject({ code: "HANDLE_BUSY" });
    expect(handle.cancels).toBe(0);
    await walk.return?.();
    expect(handle.cancels).toBe(1);
  });

  it("when a message does not decode", async () => {
    const handle = new HandleDouble([new Uint8Array([0xff])]);
    const walk = walkOf(handle);
    await expect(walk.next()).rejects.toBeInstanceOf(Error);
    expect(handle.cancels).toBe(1);
  });

  it("on break out of a stream", async () => {
    const handles: HandleDouble[] = [];
    const stream = iterableOf(() => {
      const handle = new HandleDouble([1, 2, 3].map(numberBytes));
      handles.push(handle);
      return handle;
    }, numberOf);
    for await (const value of stream) {
      if (value === 2) break;
    }
    expect(handles[0]?.cancels).toBe(1);
  });

  it("when a stream ends, handing over its values in order", async () => {
    const handle = new HandleDouble([1, 2, 3].map(numberBytes));
    const seen: number[] = [];
    for await (const value of iterableOf(() => handle, numberOf)) seen.push(value);
    expect(seen).toEqual([1, 2, 3]);
    expect(handle.cancels).toBe(1);
  });

  it("when a stream's handle rejects, throwing the typed error after the values delivered", async () => {
    const wire = callErrorBytes({
      code: "CURSOR_REJECTED",
      emitter: "example",
      platform: "PRECONDITION_FAILED",
      connectCode: "failed_precondition",
      message: "the list position was refused",
      page: { kind: PageFailure_Kind.CURSOR_EXPIRED, deliveredPages: 2, deliveredItems: 4n },
    });
    const handle = new HandleDouble([numberBytes(1), numberBytes(2), new Rejection(wire)]);
    const seen: number[] = [];
    const walk = async (): Promise<void> => {
      for await (const value of iterableOf(() => handle, numberOf, mapCallError)) seen.push(value);
    };
    const failure: unknown = await walk().catch((error: unknown) => error);
    expect(seen).toEqual([1, 2]);
    expect(failure).toBeInstanceOf(PageError);
    expect(failure).toMatchObject({ kind: "cursor_expired", deliveredPages: 2, deliveredItems: 4 });
    expect(handle.cancels).toBe(1);
  });

  it("on return() before the first next(), and once for a repeated return()", async () => {
    const handle = new HandleDouble([numberBytes(1)]);
    const walk = walkOf(handle);
    await walk.return?.();
    await walk.return?.();
    expect(await walk.next()).toEqual({ done: true, value: undefined });
    expect(handle.cancels).toBe(1);
  });

  it("when the sequence ends and the consumer returns afterwards", async () => {
    const handle = new HandleDouble([numberBytes(1)]);
    const walk = walkOf(handle);
    expect((await walk.next()).done).toBe(false);
    expect((await walk.next()).done).toBe(true);
    await walk.return?.();
    expect(handle.cancels).toBe(1);
  });

  it("opens a fresh handle for every walk", async () => {
    const handles: HandleDouble[] = [];
    const stream = iterableOf(() => {
      const handle = new HandleDouble([numberBytes(1)]);
      handles.push(handle);
      return handle;
    }, numberOf);
    expect(handles).toHaveLength(0);
    for await (const value of stream) expect(value).toBe(1);
    for await (const value of stream) expect(value).toBe(1);
    expect(handles.map((handle) => handle.cancels)).toEqual([1, 1]);
  });
});

describe("a handle that delivers more than bytes", () => {
  it("hands the whole delivery to the decoder", async () => {
    const hold = {};
    const queue: Array<readonly [Uint8Array, object]> = [[numberBytes(7), hold]];
    const handle: Handle<readonly [Uint8Array, object]> = {
      next: async () => queue.shift(),
      cancel: () => undefined,
      span: () => undefined,
    };
    const seen: object[] = [];
    const delivered = iterableOf(
      () => handle,
      ([bytes, held]) => {
        seen.push(held);
        return numberOf(bytes);
      },
    );
    for await (const value of delivered) {
      expect(value).toBe(7);
    }
    expect(seen).toEqual([hold]);
    expect(seen[0]).toBe(hold);
  });
});

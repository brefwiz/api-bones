// SPDX-License-Identifier: MIT

/** A Rust-side cursor over a sequence of messages, each delivered as its protobuf bytes. */
export interface Handle<Raw = Uint8Array> {
  /** The next message, or `undefined` when the sequence has ended. */
  next(): Promise<Raw | undefined>;
  /** Releases the Rust side, dropping anything it read ahead. */
  cancel(): void;
  /** The `traceparent` of the handle's open iteration span, or `undefined` when it is not recording. */
  span(): string | undefined;
}

/** What turns a handle's rejection into the error the caller sees. */
export type ErrorMapper = (rejection: unknown) => unknown;

/**
 * Walks a handle as an async iterator. The handle is cancelled exactly once:
 * when the sequence ends, when `next()` fails, when a delivery does not decode,
 * or when the consumer calls `return()` (a `break`, an unmount or an abort),
 * whichever comes first.
 */
function walkHandle<T, Raw>(
  handle: Handle<Raw>,
  decode: (raw: Raw) => T,
  mapError: ErrorMapper,
): AsyncIterableIterator<T> {
  let closed = false;
  const close = (): void => {
    if (closed) return;
    closed = true;
    handle.cancel();
  };
  const ended: IteratorResult<T, undefined> = { done: true, value: undefined };
  return {
    async next(): Promise<IteratorResult<T, undefined>> {
      if (closed) return ended;
      let raw: Raw | undefined;
      try {
        raw = await handle.next();
      } catch (rejection) {
        const mapped = mapError(rejection);
        // A busy refusal is about the overlapping call; the pending read still owns the handle.
        if ((mapped as { code?: unknown } | null)?.code !== "HANDLE_BUSY") close();
        throw mapped;
      }
      if (raw === undefined) {
        close();
        return ended;
      }
      try {
        return { done: false, value: decode(raw) };
      } catch (failure) {
        close();
        throw failure;
      }
    },
    async return(): Promise<IteratorResult<T, undefined>> {
      close();
      return ended;
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
}

/** A sequence that opens a fresh handle for every walk, such as a server stream. */
export function iterableOf<T, Raw = Uint8Array>(
  open: () => Handle<Raw>,
  decode: (raw: Raw) => T,
  mapError: ErrorMapper = (rejection) => rejection,
): AsyncIterable<T> {
  return { [Symbol.asyncIterator]: () => walkHandle(open(), decode, mapError) };
}

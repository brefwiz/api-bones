// SPDX-License-Identifier: MIT
// Types only: a generated wrapper builds its lists over the Rust core.
import type { Span } from "@opentelemetry/api";

/** Options a caller passes to a list method. */
export interface PageOptions {
  pageSize?: number;
  prefetch?: 0 | 1;
  signal?: AbortSignal;
  cache?: "use" | "bypass";
}

export interface Total {
  readonly value: bigint;
  readonly kind: "estimate" | "exact";
}

export interface Page<T> {
  readonly items: readonly T[];
  readonly revision: string;
  readonly total?: Total;
  readonly fromCache: boolean;
  /** True exactly when the response carried a non-empty next cursor. */
  readonly hasNext: boolean;
}

/**
 * A list a caller can read page by page, item by item, or read the first page
 * of, with no way to abandon it from outside a walk.
 */
export interface PagedList<T> {
  pages(): AsyncIterable<Page<T>>;
  items(): AsyncIterable<T>;
  /** Every item of every page, in order; a failed page fails the whole read. */
  collectAll(): Promise<T[]>;
  /** Reads the first page alone and ends its walk. */
  firstPage(): Promise<Page<T>>;
  /**
   * The list reading `pages` ahead of the consumer: 0 reads only the pages
   * asked for, 1 reads one ahead. It wins over the `prefetch` the list was
   * called with. Use the returned value: it may be this list or another one.
   */
  withPrefetch(pages: 0 | 1): PagedList<T>;
  /** Active iteration span, usable by the UI for first-row measurements. */
  readonly span?: Span;
}

/**
 * The list a generated wrapper returns: one walk of the Rust core. Its
 * operations read, refuse and end the same walk, and every refusal
 * (`HANDLE_BUSY`, `CANCELED`, `READ_STARTED`) is the core's.
 */
export interface ListCall<T> extends PagedList<T> {
  withPrefetch(pages: 0 | 1): ListCall<T>;
  /**
   * The list starting at `from`, the cursor a former page named; empty = the
   * first page. A non-empty cursor neither reads nor writes the revision
   * cache. Once reading starts it changes nothing.
   */
  resumeAt(from: string): ListCall<T>;
  /** Abandons the list; idempotent. */
  cancel(): void;
}

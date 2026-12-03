// SPDX-License-Identifier: MIT

/** What one request carried. */
export interface Seen {
  traceparent: string;
  /** The `authorization` header; empty when the request carried none. */
  authorization: string;
  timeoutMs: number;
  /** The `bones-list-cache` header; empty when the request carried none. */
  listCache: string;
  /** The `if-none-match` header; empty when the request carried none. */
  ifNoneMatch: string;
  /** The page size a list request asked for; zero for any other request or none asked. */
  pageSize: number;
}

/**
 * How `GetWidget` refuses a widget, with a service code of the emitter `api-bones-test-service`:
 * `WIDGET_LOCKED` names a `holder`, `WIDGET_EMBARGOED` an RFC 3339 instant `until`, and
 * `WIDGET_RETIRED`, which no catalog carries, names none.
 */
export interface WidgetRefusal {
  code: "WIDGET_LOCKED" | "WIDGET_EMBARGOED" | "WIDGET_RETIRED";
  holder?: string;
  until?: string;
}

/** What a scenario scripts on the server; a `null` clears a scripted change. */
export interface Patch {
  /** The scenario that runs; the server names it on every line it narrates. */
  scenario?: string;
  /** The token the running scenario's requests carry in `x-sdk-call-scenario`; a request carrying another is dropped as a stray of a closed scenario. */
  token?: string;
  widgets?: Record<string, string>;
  /** The kind of each widget, by widget id; a widget with none has the empty kind. */
  kinds?: Record<string, string>;
  /** How long the server takes to answer each widget, in milliseconds. */
  widgetDelayMs?: number;
  /** The widgets `GetWidget` refuses, by widget id; a `null` forgets the refusal of that widget. */
  refusedWidgets?: Record<string, WidgetRefusal | null>;
  parts?: Record<string, string[][]>;
  pages?: number[][];
  pageDelayMs?: number;
  ticks?: number;
  tickMs?: number;
  unavailable?: number;
  unauthenticated?: number;
  /** Refuse a watch as unauthenticated once its first tick is delivered; the refusal ends the stream. */
  unauthenticatedAfterTick?: boolean;
  /** Answer the next `count` requests as resource exhausted, naming `retryAfterSeconds` whole seconds in `retry-after`. */
  exhausted?: { count: number; retryAfterSeconds: number };
  /** Answer the next `count` requests as an internal failure, which the SDK never retries; a whole number. */
  failing?: number;
  switchTo?: string | null;
  switchOnPage?: { index: number; subject: string } | null;
  refreshTo?: string | null;
  /** Refuse the cursor of the zero-based `page` as expired for the next `count` requests of it. */
  expireAtPage?: { page: number; count: number } | null;
  garble?: boolean;
}

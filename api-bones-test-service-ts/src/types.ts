// SPDX-License-Identifier: MIT

/** What one request carried. */
export interface Seen {
  /** `Service/Method`, without the package. */
  method: string;
  traceparent: string;
  /** The `baggage` header; absent when the request carried none. */
  baggage?: string;
  /** The `accept-language` header; absent when the request named no language. */
  acceptLanguage?: string;
  /** The `x-client-sdk` header; absent when the request carried none. */
  clientSdk?: string;
  /** The `authorization` header; empty when the request carried none. */
  authorization: string;
  timeoutMs: number;
  /** The `bones-list-cache` header; empty when the request carried none. */
  listCache: string;
  /** The `if-none-match` header; empty when the request carried none. */
  ifNoneMatch: string;
  /** The page size a list request asked for; zero for any other request or none asked. */
  pageSize: number;
  /** The `cookie` header; empty when the request carried none. */
  cookie: string;
  /** The `origin` header; empty when the request carried none. */
  origin: string;
  /** The `x-csrf-token` header; empty when the request carried none. */
  csrf: string;
}

/**
 * How `GetWidget` refuses a widget, with a service code of the emitter `api-bones-test-service`:
 * `WIDGET_LOCKED` names a `holder` or omits it, `WIDGET_EMBARGOED` an RFC 3339 instant `until`, and
 * `WIDGET_RETIRED`, which no catalog carries, names none. `VALIDATION_FAILED`, with no emitter,
 * refuses the request as invalid and names the `violations`, one detail each, in order.
 * `PLAN_LIMIT_REACHED`, with no emitter, refuses the request as over the plan's `limit`.
 */
export interface WidgetRefusal {
  code: "WIDGET_LOCKED" | "WIDGET_EMBARGOED" | "WIDGET_RETIRED" | "VALIDATION_FAILED" | "PLAN_LIMIT_REACHED" | "SHORT" | "OVERLOADED";
  holder?: string;
  until?: string;
  /** The emitter the refusal names in place of the test service's. */
  emitter?: string;
  /** The argument of `SHORT`, a whole number. */
  missingUnits?: number;
  /** The argument of `OVERLOADED`. */
  excessKilos?: number;
  violations?: WidgetViolation[];
  /** The reached limit of `PLAN_LIMIT_REACHED`, and the whole seconds its `retry-after` names. */
  limit?: { productCode: string; item: string; used: number; allowed: number; retryAfterSeconds: number; kind?: number };
  /** A second `ErrorInfo` of `PLAN_LIMIT_REACHED`, after the requirement. */
  further?: { code: string; emitter: string; missingUnits: number };
}

/**
 * One violation detail of a refusal: the field and the rule that failed, with the `bound` the
 * message of that rule takes under the rule's name when it has one; or a detail of the violation
 * type whose bytes decode as no violation.
 */
export type WidgetViolation = { field: string; rule: string; bound?: number } | { unreadable: true };

/** What a scenario scripts on the server; a `null` clears a scripted change. */
export interface Patch {
  /** The scenario that runs; the server names it on every line it narrates. */
  scenario?: string;
  /** The token the running scenario's requests carry in `x-sdk-call-scenario`; a request carrying another is dropped as a stray of a closed scenario. */
  token?: string;
  widgets?: Record<string, string>;
  /** The kind of each widget, by widget id; a widget with none has the empty kind. */
  kinds?: Record<string, string>;
  /** The color number of each widget, by widget id; a widget with none has color `0`. A number the contract does not name is answered as is. */
  colors?: Record<string, number>;
  /** How long the server takes to answer each widget, in milliseconds. */
  widgetDelayMs?: number;
  /** The `baggage` header every answer carries. */
  answerBaggage?: string;
  /** The origin every request is redirected to with a `307`. */
  redirectTo?: string;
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
  /** Answer the next `count` requests as resource exhausted, naming `retryAfterSeconds` whole seconds in `retry-after`; the first `after` requests are admitted before them. */
  exhausted?: { count: number; retryAfterSeconds: number; after?: number };
  /** Answer the next `count` requests as an internal failure, which the SDK never retries; a whole number. */
  failing?: number;
  /** Refuse the next `count` requests for want of a new CSRF token, handing over `csrf-rotated`. */
  staleCsrf?: number;
  /** Refuse the next `count` HTTP/2 streams with `REFUSED_STREAM`, which states they were never processed. */
  refuseUnprocessed?: number;
  switchTo?: string | null;
  switchOnPage?: { index: number; subject: string } | null;
  refreshTo?: string | null;
  /** Refuse the cursor of the zero-based `page` as expired for the next `count` requests of it. */
  expireAtPage?: { page: number; count: number } | null;
  garble?: boolean;
}

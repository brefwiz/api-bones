// SPDX-License-Identifier: MIT
//
// The fetch every anonymous lane (public reads, public writes) and the session lane share:
// the credentials mode is fixed per lane, and a transport failure is classified as a Connect
// error. An anonymous fetch also strips every header that could identify the caller.

import { Code, ConnectError } from "@connectrpc/connect";

import { CSRF_HEADER } from "./csrf.js";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Fetch with the given credentials mode, and classify transport failures as
 * Connect errors.
 *
 * Without the catch, a network-level failure escapes as a raw fetch TypeError,
 * so callers see an opaque exception instead of a Connect code and cannot tell
 * "server said no" from "server unreachable". Abort and timeout map to
 * Canceled; everything else is Unavailable.
 */
export function classifiedFetch(
  fetchImpl: typeof globalThis.fetch,
  credentials: RequestCredentials,
): typeof globalThis.fetch {
  return async (input, init) => {
    try {
      const anonymousHeaders = credentials === "omit" ? new Headers(init?.headers ?? (input as Request).headers) : undefined;
      if (anonymousHeaders) for (const name of ["authorization", "proxy-authorization", "brefwiz-relayed-credential", "cookie", CSRF_HEADER]) anonymousHeaders.delete(name);
      return await fetchImpl(input, {
        ...init,
        credentials,
        ...(anonymousHeaders ? { headers: anonymousHeaders } : {}),
        cache: init?.method === "GET" && credentials === "include" ? "no-cache" : init?.cache,
      });
    } catch (error) {
      if (isRecord(error) && (error.name === "AbortError" || error.name === "TimeoutError")) {
        const message = typeof error.message === "string" ? error.message : "request canceled";
        throw new ConnectError(message, Code.Canceled, undefined, undefined, error);
      }
      throw ConnectError.from(error, Code.Unavailable);
    }
  };
}

/**
 * An anonymous lane's path: nothing that identifies the caller -- no cookie, no
 * stored credential, no authorization, relayed-credential or CSRF header, whoever
 * set it. Its answers are shared-cacheable, so the browser cache is left to
 * honour them.
 */
export function anonymous(fetchImpl: typeof globalThis.fetch): typeof globalThis.fetch {
  return classifiedFetch(fetchImpl, "omit");
}

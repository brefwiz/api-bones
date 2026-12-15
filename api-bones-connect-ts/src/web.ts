// SPDX-License-Identifier: MIT
//
// Canonical browser Connect transport.
//
// Moved verbatim in behaviour from core-ui's src/api/connect-client.ts so the
// two runtime adapters can share one policy vocabulary. Everything browser-only
// stays here and only here: the CSRF synchronizer echo, `credentials: "include"`,
// and the GET transport. A Node service must never acquire those by importing a
// transport — that is how a CLI ends up depending on `document`.

import {
  create,
  type DescMessage,
  type DescMethodUnary,
  type MessageInitShape,
  type MessageShape,
} from "@bufbuild/protobuf";
import { base64Encode } from "@bufbuild/protobuf/wire";
import { Code, ConnectError, type Interceptor, type Transport } from "@connectrpc/connect";
import { createClientMethodSerializers, createMethodUrl } from "@connectrpc/connect/protocol";
import { createConnectTransport, createGrpcWebTransport } from "@connectrpc/connect-web";

import { preparedTransport, preparationMetadata, preparationBoundary, preparationAttempt, preparationAuth, preparationSession, anonymousSession, type SessionSource } from "./platform-client.js";
export { createPlatformClient, anonymousSession, type SessionSource, type SessionSnapshot } from "./platform-client.js";
export { localeInterceptor, setLocaleSource, type LocaleSource } from "./locale.js";
import type { BackoffOptions } from "./backoff.js";
import {
  eligibleBrowserReadPolicy,
  eligiblePublicReadPolicy,
  assertSupportedPolicySchema,
  indexGeneratedPolicy,
  MAX_CONNECT_GET_URL_BYTES,
  publicLaneUrl,
  type SdkTransportProfile,
} from "./policy.js";
import {
  makeConnectionFailureNormalizer,
  makeRetryInterceptor,
  rpcIdentity,
  type RetryEvent,
} from "./retry.js";
import { pageShared } from "./page-state.js";
import { CSRF_HEADER, csrfReplayToken } from "./csrf.js";
import { makePreconditionInterceptor } from "./precondition.js";
import { SDK_HEADER } from "./sdk-client.js";
import { SDK_CLIENT_BROWSER } from "./generated/package-version.generated.js";
import { makeStreamKeepaliveInterceptor } from "./stream-keepalive.js";
import { coalesceReads } from "./inflight.js";

export interface ConnectTransportOptions {
  baseUrl: string;
  /** Composition-root profile. Browser GET is opt-in through `webapp`. */
  profile: SdkTransportProfile;
  /** Generated, complete policy document emitted beside the SDK. */
  policy: unknown;
  /**
   * BFF mode (default): omit this. The transport sends credentials (the opaque
   * session cookie) on every request and never touches a bearer — no token ever
   * lives in JS. Provide a `getToken` only for the legacy direct-bearer path;
   * when present, `Authorization: Bearer <token>` is added.
   */
  getToken?: () => string | null | undefined;
  /** The SDK producer's atomic identity and credential source. */
  session?: SessionSource;
  /**
   * Called when the server returns Unauthenticated. Typically triggers a logout
   * or redirect to the login page.
   */
  onUnauthorized?: () => void;
  /**
   * Wire encoding. Defaults to binary protobuf, which is the platform
   * default on both hops — see `rpc_protocols` in SPEC.md.
   *
   * Set false for JSON when a body has to be readable in browser devtools.
   * A Connect server built from the same protos serves either, so this is a
   * debugging choice rather than a compatibility one.
   */
  useBinaryFormat?: boolean;
  /** Fall back to gRPC-Web transport instead of Connect protocol. */
  useGrpcWeb?: boolean;
  /** Retry options for transient unary failures. */
  retry?: BackoffOptions;
  /**
   * Observes each retried attempt: method, 1-based attempt number, error
   * code and the delay before the next try. Never called for a call that
   * succeeds on its first attempt or for a non-retryable method. A throwing
   * observer is caught and ignored rather than failing the call.
   */
  onRetry?: (event: RetryEvent) => void;
  /** Product interceptors, including tracing, composed ahead of core interceptors. */
  interceptors?: readonly Interceptor[];
  /** Fetch override for browser adapters and focused transport tests. */
  fetch?: typeof globalThis.fetch;
}



/**
 * The latest synchronizer the BFF handed out, per BFF origin. Shared per page so
 * every transport built against the same origin on a page (the shared UI
 * package and each product SDK) echoes one token instead of each rediscovering
 * its own.
 */
const csrfTokens = pageShared("csrf-tokens", () => new Map<string, string>(), (v): v is Map<string, string> => v instanceof Map);

function csrfKey(baseUrl: string): string {
  try {
    return new URL(baseUrl, globalThis.location?.href).origin;
  } catch {
    return baseUrl;
  }
}

const CSRF_STORAGE_PREFIX = "brefwiz.csrf-synchronizer:";

/** The tab-scoped store a synchronizer survives a page load in, when there is one. */
function tabStorage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> | null {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}

function storedCsrfToken(key: string): string | null {
  try {
    return tabStorage()?.getItem(CSRF_STORAGE_PREFIX + key) || null;
  } catch {
    return null;
  }
}

/**
 * Drop the synchronizer learned for a BFF origin, in memory and in the tab's
 * storage. Call it when the session ends (logout) so a later session on this
 * tab does not present the previous session's token.
 */
export function forgetCsrfSynchronizer(baseUrl: string): void {
  const key = csrfKey(baseUrl);
  csrfTokens.delete(key);
  try {
    tabStorage()?.removeItem(CSRF_STORAGE_PREFIX + key);
  } catch {
    // Storage refused: nothing persisted to forget.
  }
}

/** Read a synchronizer token rendered into the page `<meta>`, if any. */
function getCsrfTokenFromMeta(): string | null {
  if (typeof document === "undefined") return null;
  return document.querySelector('meta[name="csrf-token"]')?.getAttribute("content") || null;
}

/** The synchronizer a call to this BFF origin would carry now, if any. */
function currentCsrfToken(key: string): string | null {
  return (
    csrfTokens.get(key) ??
    (key === globalThis.location?.origin ? getCsrfTokenFromMeta() : null) ??
    storedCsrfToken(key)
  );
}

/**
 * Who a call is made as, for in-flight read sharing: the session's identity
 * key, the bearer `getToken` hands out, or -- in BFF mode, where the session
 * cookie is out of reach -- the session-bound CSRF synchronizer the call would
 * carry. Calls under different answers never share a request. `null` when no
 * credential is known (an empty key, token or synchronizer) or the source
 * cannot answer: the call is never shared (a session with an empty key is then
 * refused by the session binding).
 */
function callerIdentity(
  baseUrl: string,
  session: SessionSource | undefined,
  getToken: (() => string | null | undefined) | undefined,
): () => string | null {
  const key = csrfKey(baseUrl);
  return () => {
    try {
      if (session) {
        const k = session.snapshot().identityKey;
        return k ? `session:${k}` : null;
      }
      if (getToken) {
        const t = getToken();
        return t ? `bearer:${t}` : null;
      }
      const csrf = currentCsrfToken(key);
      return csrf ? `bff:${csrf}` : null;
    } catch {
      return null;
    }
  };
}

/**
 * Echo the BFF's CSRF synchronizer as `X-CSRF-Token`.
 *
 * The BFF issues a session-bound token on the response that establishes the
 * session and refreshes it on every response under that session, including a
 * refusal. This interceptor keeps the latest one it saw and attaches it to
 * each request. A unary call refused with PermissionDenied whose refusal
 * carries a token different from the one sent was stopped by the BFF's CSRF
 * layer before reaching the handler, so it is replayed exactly once with the
 * fresh token. Streams are never replayed. Token values are never logged.
 *
 * The latest token is also kept in the tab's `sessionStorage` per origin, so a
 * cold page load's first unsafe call already carries it; a stale one is
 * refused and replayed as above. Without usable storage the in-memory copy
 * is all there is.
 *
 * An Unauthenticated refusal ends the session. A token it hands back is kept,
 * so the call that renews the session carries it; a refusal without one drops
 * the token held. Neither is replayed.
 *
 * It also states the client identity on a request that carries none. It runs
 * after the product interceptors, so an identity they set is the one sent.
 */
function makeCsrfInterceptor(baseUrl: string): Interceptor {
  const key = csrfKey(baseUrl);
  const remember = (token: string | null | undefined): void => {
    if (!token) return;
    csrfTokens.set(key, token);
    try {
      tabStorage()?.setItem(CSRF_STORAGE_PREFIX + key, token);
    } catch {
      // Storage refused: the in-memory copy still serves this page.
    }
  };
  return (next) => async (req) => {
    if (!req.header.has(SDK_HEADER)) req.header.set(SDK_HEADER, SDK_CLIENT_BROWSER);
    const sent = currentCsrfToken(key);
    if (sent) req.header.set(CSRF_HEADER, sent);
    const onWire = req.header.get(CSRF_HEADER);

    try {
      const res = await next(req);
      remember(res.header.get(CSRF_HEADER));
      return res;
    } catch (err) {
      const refusal = ConnectError.from(err);
      const fresh = refusal.metadata.get(CSRF_HEADER);
      remember(fresh);
      if (refusal.code === Code.Unauthenticated) {
        if (!fresh) forgetCsrfSynchronizer(baseUrl);
        throw err;
      }
      const status = refusal.code === Code.PermissionDenied ? 403 : 0;
      const replayWith = req.stream ? null : csrfReplayToken(status, fresh ?? null, onWire);
      if (!replayWith) throw err;
      req.header.set(CSRF_HEADER, replayWith);
      try {
        const res = await next(req);
        remember(res.header.get(CSRF_HEADER));
        return res;
      } catch (second) {
        remember(ConnectError.from(second).metadata.get(CSRF_HEADER));
        throw second;
      }
    }
  };
}

function makeUnauthInterceptor(onUnauthorized: () => void): Interceptor {
  return (next) => async (req) => {
    try {
      return await next(req);
    } catch (err) {
      if (err instanceof ConnectError && err.code === Code.Unauthenticated) {
        onUnauthorized();
      }
      throw err;
    }
  };
}

function encodedConnectGetUrlBytes<I extends DescMessage, O extends DescMessage>(
  baseUrl: string,
  method: DescMethodUnary<I, O>,
  input: MessageInitShape<I>,
  useBinaryFormat: boolean,
): number {
  const { serialize } = createClientMethodSerializers(method, useBinaryFormat);
  const message = create(method.input, input);
  const bytes = serialize(message as MessageShape<I>);
  const encodedMessage = useBinaryFormat
    ? base64Encode(bytes, "url")
    : encodeURIComponent(new TextDecoder().decode(bytes));
  const query = useBinaryFormat
    ? `?connect=v1&encoding=proto&base64=1&message=${encodedMessage}`
    : `?connect=v1&encoding=json&message=${encodedMessage}`;
  return new TextEncoder().encode(`${createMethodUrl(baseUrl, method)}${query}`).byteLength;
}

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
function classifiedFetch(
  fetchImpl: typeof globalThis.fetch,
  credentials: RequestCredentials,
): typeof globalThis.fetch {
  return async (input, init) => {
    try {
      const anonymousHeaders = credentials === "omit" ? new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined)) : undefined;
      if (anonymousHeaders) for (const name of ["authorization", "brefwiz-relayed-credential", "cookie", CSRF_HEADER]) anonymousHeaders.delete(name);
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

/** The session-bearing path: the opaque session cookie goes with every call. */
function withCredentials(fetchImpl: typeof globalThis.fetch): typeof globalThis.fetch {
  return classifiedFetch(fetchImpl, "include");
}

/** The one caller header the public lane carries: the viewer's language, which its answers vary on. */
function languageOnly(header: HeadersInit | undefined): HeadersInit | undefined {
  const language = new Headers(header).get("accept-language");
  return language === null ? undefined : { "accept-language": language };
}

/**
 * The public lane's path: nothing that identifies the caller -- no cookie, no
 * stored credential, and no header but `Accept-Language`, which a
 * cross-origin browser sends without asking permission first. Its answers are
 * shared-cacheable, so the browser cache is left to honour them.
 */
function anonymous(fetchImpl: typeof globalThis.fetch): typeof globalThis.fetch {
  return classifiedFetch(fetchImpl, "omit");
}

/**
 * Build a Connect transport preconfigured for all brefwiz services.
 *
 * Under the `webapp` profile, a method the generated policy marks
 * `publicRead` goes to the product's public lane (derived from `baseUrl`) as
 * a credential-free Connect GET, whatever else the transport carries: no
 * bearer, no CSRF token, no product interceptor. That is the one shape an
 * embedded component on another site can use, and the only one the lane
 * serves.
 *
 * Concurrent identical calls to a method the policy declares
 * `NO_SIDE_EFFECTS` share one request: same method, encoded request, caller
 * headers, timeout and caller identity. Each caller gets its own copy of the
 * answer; one caller aborting leaves the others waiting, and the request is
 * aborted only when every caller has. Nothing is held once it settles.
 * Mutations, streams and calls carrying context values are never shared.
 *
 * @example
 * ```ts
 * import { configureConnectTransport } from "@brefwiz/api-bones-connect/web";
 * import { createClient } from "@connectrpc/connect";
 * import { RulesService } from "./generated/rules_connect";
 * import policy from "./generated/connect-method-policy.json";
 *
 * const transport = configureConnectTransport({
 *   baseUrl: import.meta.env.VITE_API_URL,
 *   profile: "webapp",
 *   policy,
 * });
 *
 * const rulesClient = createClient(RulesService, transport);
 * ```
 */
export function configureConnectTransport(opts: ConnectTransportOptions): Transport {
  if (opts.session && opts.getToken) throw new Error("session and getToken are exclusive credential sources");
  const {
    baseUrl,
    profile,
    policy,
    getToken,
    onUnauthorized,
    useBinaryFormat,
    useGrpcWeb,
    retry,
    onRetry,
  } = opts;
  assertSupportedPolicySchema(policy);
  const policyByRpc = indexGeneratedPolicy(policy);

  const interceptors: Interceptor[] = [
    ...(opts.interceptors ?? []).map(preparationMetadata),
    // Outermost of the core interceptors: nothing below it, a rotating
    // stream's legs included, ever reads a keepalive.
    makeStreamKeepaliveInterceptor(),
    ...(opts.session ? [preparationSession(opts.session)] : getToken ? [preparationAuth(getToken)] : []),
    preparationMetadata(makeCsrfInterceptor(baseUrl)),
    ...(onUnauthorized ? [makeUnauthInterceptor(onUnauthorized)] : []),
    // Ahead of retry: a mutating call carries its default precondition on
    // every attempt, not just the first.
    preparationMetadata(makePreconditionInterceptor({ policyByRpc })),
    preparationBoundary,
    // Outside the retry interceptor: `isConnectionWriteFailure` matches on the
    // Internal code, so re-coding any earlier would make these unretryable.
    makeConnectionFailureNormalizer(),
    makeRetryInterceptor({ policyByRpc, backoff: retry, onRetry }),
    preparationAttempt(getToken, opts.session),
  ];

  const transportOpts = {
    baseUrl,
    useBinaryFormat: useBinaryFormat ?? true,
    interceptors,
    fetch: opts.session === anonymousSession ? anonymous(opts.fetch ?? globalThis.fetch) : withCredentials(opts.fetch ?? globalThis.fetch),
  };

  const postTransport = useGrpcWeb
    ? createGrpcWebTransport(transportOpts)
    : createConnectTransport(transportOpts);
  // Concurrent identical side-effect-free reads share one request; see
  // `coalesceReads`. Mutations and calls under another identity never do.
  const shared = (transport: Transport): Transport =>
    preparedTransport(coalesceReads(transport, policyByRpc, callerIdentity(baseUrl, opts.session, getToken)), opts.session);
  if (profile !== "webapp" || useGrpcWeb) return shared(postTransport);

  const getTransport = createConnectTransport({
    ...transportOpts,
    useHttpGet: true,
  });
  // Built on first use: a transport whose policy declares no public read
  // never needs the lane at all.
  let publicTransport: Transport | undefined;
  const lane = (): Transport =>
    (publicTransport ??= createConnectTransport({
      baseUrl: publicLaneUrl(baseUrl),
      useBinaryFormat: useBinaryFormat ?? true,
      useHttpGet: true,
      interceptors: [preparationBoundary, makeConnectionFailureNormalizer(), preparationAttempt()],
      fetch: anonymous(opts.fetch ?? globalThis.fetch),
    }));

  return shared({
    async unary(method, signal, timeoutMs, header, input, contextValues) {
      const declared = policyByRpc.get(rpcIdentity(method));
      if (eligiblePublicReadPolicy(declared)) {
        return lane().unary(method, signal, timeoutMs, languageOnly(header), input, contextValues);
      }
      const methodPolicy = eligibleBrowserReadPolicy(declared);
      if (!methodPolicy) {
        return postTransport.unary(method, signal, timeoutMs, header, input, contextValues);
      }
      const urlBytes = encodedConnectGetUrlBytes(baseUrl, method, input, useBinaryFormat ?? true);
      const maxBytes = Math.min(MAX_CONNECT_GET_URL_BYTES, methodPolicy.maxEncodedUrlBytes);
      const selected = urlBytes <= maxBytes ? getTransport : postTransport;
      return selected.unary(method, signal, timeoutMs, header, input, contextValues);
    },
    stream(method, signal, timeoutMs, header, input, contextValues) {
      return postTransport.stream(method, signal, timeoutMs, header, input, contextValues);
    },
  });
}
export * from "./batch.js";

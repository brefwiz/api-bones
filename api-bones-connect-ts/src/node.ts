// SPDX-License-Identifier: MIT
//
// Canonical Node/service Connect transport.
//
// This is the half that did not exist. The browser adapter has always been able
// to name its profile; a CLI, a mesh service, or a test harness had no
// canonical helper at all, so every one of them constructed a transport by hand
// — which is what `connect-read-profile` flags, and what nobody could fix
// because there was nothing to migrate to.
//
// A service transport is POST-only BY CONSTRUCTION, not by policy. The profile
// enum's only behavioural effect is browser GET eligibility, and a Node process
// issues no browser requests: there is no cache to populate, no URL length
// limit to respect, and no cross-origin credential story. So this adapter
// accepts the same policy document as the browser one and uses it for nothing
// but validation — see `configureNodeConnectTransport` for why it takes it at
// all rather than pretending the two profiles are unrelated.

import type { Interceptor, Transport } from "@connectrpc/connect";
import { Code, ConnectError } from "@connectrpc/connect";
import {
  compressionBrotli,
  compressionGzip,
  createConnectTransport,
} from "@connectrpc/connect-node";

import { preparedTransport, preparationMetadata, preparationBoundary, preparationAttempt, preparationAuth, preparationSession, type SessionSource } from "./platform-client.js";
export { createPlatformClient, anonymousSession, type SessionSource, type SessionSnapshot } from "./platform-client.js";
export { localeInterceptor, setLocaleSource, type LocaleSource } from "./locale.js";
import type { BackoffOptions } from "./backoff.js";
import { ObservedHttp2SessionManager } from "./node-http2.js";
import {
  ConnectionFactsRecorder,
  createDiagnosticAgent,
  makeConnectionDiagnosticsInterceptor,
  resolveTlsIdentity,
  type NodeTlsIdentity,
  type NodeTlsIdentitySource,
} from "./node-diagnostics.js";
import { unidentifiedRefusal } from "./in-fleet.js";
import { neverRetryingRefusals } from "./local-refusal.js";
import { operatorPeerConnection, type OperatorPeer } from "./operator-peer.js";
import { assertSupportedPolicySchema, indexGeneratedPolicy, type SdkTransportProfile } from "./policy.js";
import {
  makeConnectionFailureNormalizer,
  makeRetryInterceptor,
  type RetryEvent,
} from "./retry.js";
import { makePreconditionInterceptor } from "./precondition.js";
import { makeSdkClientInterceptor } from "./sdk-client.js";
import { makeStreamKeepaliveInterceptor } from "./stream-keepalive.js";
import { pinnedPeerTlsOptions, startWatcherSafe, type PeerPathRule, type PinnedPeer } from "@brefwiz/spiffe-client";
import { clientTlsIdentityFor, WATCHER_ATTEMPTS, WorkloadIdentityError } from "./workload-identity.js";

// Workload API identity reads the local SPIFFE socket and validates X.509 with
// node:crypto, so it ships with the Node transport. From the root entry it put
// Node built-ins into every browser bundle that imported the policy helpers.
export {
  WorkloadIdentityError,
  workloadClientTlsIdentity,
  clientTlsIdentityFor,
  trustDomainOf,
  workloadPeer,
  workloadPeerFor,
  peerSpiffeId,
  MANAGED_APPLICATION_PORT,
  WATCHER_ATTEMPTS,
} from "./workload-identity.js";
export type { OperatorPeer, PinnedPeer };
export type { WorkloadIdentityErrorKind, WorkloadPeer } from "./workload-identity.js";

/**
 * A Node Connect transport that owns its connections and can release them.
 * `close()` destroys the keep-alive sockets (HTTP/1.1) or the shared session
 * (HTTP/2) the transport created, and is safe to call more than once. Calls
 * made after `close()` open fresh connections, so close only when done.
 */
export type ClosableTransport = Transport & { close(): void };

export interface NodeConnectTransportOptions {
  baseUrl: string;
  /**
   * Accepted for symmetry with the browser adapter and validated, but a Node
   * transport is always the service profile in behaviour. Passing "webapp"
   * here is a composition-root mistake — a Node process cannot make a browser
   * request — so it is rejected rather than silently downgraded.
   */
  profile: SdkTransportProfile;
  /**
   * The generated policy document. Not used to select a verb here (a service
   * transport has no GET path), but parsed so a malformed or drifted artifact
   * fails at composition time in services too, rather than only in webapps.
   * That keeps one artifact honest across both runtimes instead of leaving
   * services free to ship a policy nothing ever reads.
   */
  policy?: unknown;
  /** Bearer token provider for service-to-service calls. */
  getToken?: () => string | null | undefined;
  /** The SDK producer's atomic identity and credential source. */
  session?: SessionSource;
  /** Called when the server returns Unauthenticated. */
  onUnauthorized?: () => void;
  /**
   * Wire encoding. Defaults to binary protobuf, which is the platform
   * default on both hops — see `rpc_protocols` in SPEC.md.
   *
   * Set false for JSON when a body has to be readable in a proxy or a log.
   * A Connect server built from the same protos serves either, so this is a
   * debugging choice rather than a compatibility one.
   */
  useBinaryFormat?: boolean;
  /** Retry options for transient unary failures. */
  retry?: BackoffOptions;
  /**
   * Observes each retried attempt: method, 1-based attempt number, error
   * code and the delay before the next try. Never called for a call that
   * succeeds on its first attempt or for a non-retryable method. A throwing
   * observer is caught and ignored rather than failing the call.
   */
  onRetry?: (event: RetryEvent) => void;
  /** Product interceptors, composed ahead of the core ones. */
  interceptors?: readonly Interceptor[];
  /** HTTP version. Default "2" — services talk h2 to the mesh. */
  httpVersion?: "1.1" | "2";
  /**
   * Client TLS identity for an mTLS peer.
   *
   * Not a knob — a mesh workload's identity is runtime state, and without a way
   * to carry it the canonical helper is unusable by exactly the services that
   * most need what it composes. That is the gap that left every mTLS caller
   * hand-rolling connect-node.
   *
   * Pass a function when the identity rotates (a SPIFFE SVID does). It is
   * called per connection, not per transport, so a rotating identity needs no
   * transport rebuild — which is what a caller doing this by hand has to do,
   * and doing so discards the socket pool on every call. Node keys its pool by
   * the resolved TLS material, so a rotation opens a fresh pool bucket on its
   * own and connections already established finish on the identity they
   * started with.
   */
  /**
   * Supplying this at all is the outside-the-mesh case. An in-fleet caller
   * omits it and gets its identity from the Workload API — naming a cert, key
   * or CA here is the consumer assembling trust, which is what this transport
   * exists to stop.
   *
   * Without both `cert` and `key` the peer must be outside the fleet: a call to
   * an in-fleet host (a single DNS label, `<label>.<ns>.svc` or
   * `<label>.<ns>.svc.cluster.local`; not `localhost`) is refused before
   * anything is dialed, `WORKLOAD_IDENTITY_UNAVAILABLE` over `https` and
   * `INSECURE_IN_FLEET` otherwise. An `https` transport with neither `tls`,
   * `pinnedPeer` nor a Workload API is not composed at all: it throws
   * {@link WorkloadIdentityError} with code `WORKLOAD_IDENTITY_UNAVAILABLE`.
   */
  tls?: NodeTlsIdentity | (() => NodeTlsIdentity);
  /**
   * A caller with no SVID reaches one SPIFFE peer: the server must chain to
   * `bundle` and name exactly `peer`. No client certificate is sent and the
   * Workload API is never read. An `https://` base URL only, and exclusive of
   * `tls`, which would be a second identity mode.
   *
   * A pin reaches an in-fleet host although it sends no certificate: the peer
   * is named exactly, as by the Rust transport's `bootstrap`.
   *
   * The pin is the SPIFFE client's `pinnedPeerTlsOptions`, handed to the agent
   * unchanged; this transport adds no verification of its own.
   *
   * @throws {SpiffeError} `invalid_peer_id` / `invalid_trust_bundle`, before any
   * connection.
   */
  pinnedPeer?: PinnedPeer;
  /**
   * A caller holding a credential and no workload identity reaches one fleet
   * peer: the server must chain to `bundle`. Where `serverId` is given, its
   * leaf presents exactly that ID, signed by a root directly or through
   * intermediates that may vouch for it; where it is
   * omitted, its leaf names the host of the base URL on a path with no
   * intermediate naming a SPIFFE ID. A server whose chain does not verify, or
   * whose leaf is a CA, is `PEER_ANCHOR_REFUSED`; any other is
   * `PEER_IDENTITY_REFUSED`. The rule is that of `HttpTransport::operator`, run
   * as WASM.
   *
   * No client certificate is sent, the Workload API is never read, TLS sessions
   * are never resumed, and `authorization` is the only credential sent. A call
   * is refused before anything is dialed when the request carries a cookie, a
   * relayed credential or a CSRF token (`failed_precondition`, no code), when
   * the base URL is not `https://` or carries userinfo
   * (`INSECURE_ANCHORED_PEER`), and when the host is outside the fleet or
   * resolves to any loopback, link-local or cloud metadata address
   * (`PEER_DESTINATION_REFUSED`). No refusal of this client is retried.
   * Exclusive of `tls` and `pinnedPeer`.
   *
   * @throws {SpiffeError} `invalid_peer_id`, before any connection.
   * @throws {ConnectError} `UNUSABLE_ANCHOR` for a bundle that is no anchor,
   * before any connection.
   */
  operatorPeer?: OperatorPeer;
  /**
   * Admits the path an in-fleet server's leaf was issued through. Required
   * whenever the transport takes its identity from the Workload API (an
   * `https://` base URL with neither `tls` nor `pinnedPeer`); the caller
   * supplies it and this package never defaults it.
   */
  pathRule?: PeerPathRule;
  /**
   * Per-call deadline in milliseconds, applied when the caller sets none.
   *
   * A transport with no default deadline waits forever on a peer that accepts
   * the connection and then says nothing — the failure mode a tier-zero
   * bootstrap call cannot afford, since nothing downstream of it has started
   * yet to notice.
   */
  defaultTimeoutMs?: number;
}



function holdsCertificate({ cert, key }: NodeTlsIdentity): boolean {
  return Boolean(cert?.length) && Boolean(key?.length);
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

/**
 * Build the canonical Connect transport for a Node service, CLI, or harness.
 *
 * Deliberately carries no browser machinery: no CSRF meta-tag read, no
 * `credentials: "include"`, no GET transport. Those are browser-only concerns,
 * and importing them into a service is how a CLI ends up depending on `document`.
 *
 * @example
 * ```ts
 * import { configureNodeConnectTransport } from "@brefwiz/api-bones-connect/node";
 * import policy from "./generated/connect-method-policy.json";
 *
 * const transport = configureNodeConnectTransport({
 *   baseUrl: process.env.SERVICE_URL!,
 *   profile: "service",
 *   policy,
 * });
 * ```
 */
export async function configureNodeConnectTransport(
  opts: NodeConnectTransportOptions,
): Promise<ClosableTransport> {
  const { profile, policy, getToken, onUnauthorized, useBinaryFormat, retry, onRetry } =
    opts;
  if (opts.session && getToken) throw new Error("session and getToken are exclusive credential sources");

  if (profile !== "service") {
    throw new Error(
      `configureNodeConnectTransport: profile must be "service" (got "${profile}"). ` +
        "A Node process cannot issue browser requests, so the webapp profile has no " +
        "meaning here — use @brefwiz/api-bones-connect/web in a browser composition root.",
    );
  }

  // Parsed for its failure as well as its result: indexGeneratedPolicy fails
  // closed to an empty map, so an empty index alongside a non-empty document
  // means the artifact is malformed or has duplicate RPCs. Catching that here
  // stops a drifted policy from being noticed only once a webapp consumes it.
  //
  // The same index then decides retry eligibility, so a service that ships no
  // policy simply gets no retries rather than blind ones.
  assertSupportedPolicySchema(policy);
  const policyByRpc = indexGeneratedPolicy(policy);
  if (policy !== undefined) {
    const declared = (policy as { methods?: unknown })?.methods;
    if (Array.isArray(declared) && declared.length > 0 && policyByRpc.size === 0) {
      throw new Error(
        "configureNodeConnectTransport: connect-method-policy.json is malformed or has " +
          "duplicate RPC entries. Regenerate it (check-connect-read-profile.py --write) " +
          "rather than hand-editing.",
      );
    }
  }

  const httpVersion = opts.httpVersion ?? "2";

  if (opts.operatorPeer !== undefined && (opts.tls !== undefined || opts.pinnedPeer !== undefined)) {
    throw new Error(
      "configureNodeConnectTransport: `operatorPeer`, `pinnedPeer` and `tls` are exclusive identity modes",
    );
  }
  // Ahead of every reading of the base URL: the operator rule judges it first.
  const operator =
    opts.operatorPeer === undefined ? undefined : await operatorPeerConnection(opts.baseUrl, opts.operatorPeer);
  const baseUrl = operator?.baseUrl ?? opts.baseUrl;

  // An https:// peer is an in-fleet peer unless the caller said otherwise by
  // passing `tls`. Resolving the watcher here — once per transport — keeps the
  // per-connection hook below synchronous, so a rotating SVID still takes
  // effect on the next connection without rebuilding the transport.
  const isTls = new URL(baseUrl).protocol === "https:";
  let tlsSource: NodeTlsIdentitySource | undefined = opts.tls;

  if (opts.pinnedPeer !== undefined) {
    if (opts.tls !== undefined) {
      throw new Error(
        "configureNodeConnectTransport: `pinnedPeer` and `tls` are exclusive identity modes",
      );
    }
    if (!isTls) {
      throw new Error("configureNodeConnectTransport: `pinnedPeer` needs an https:// baseUrl");
    }
    tlsSource = pinnedPeerTlsOptions(opts.pinnedPeer);
  }

  if (operator !== undefined && isTls) tlsSource = operator.tls;

  if (tlsSource === undefined && isTls) {
    const pathRule = opts.pathRule;
    if (pathRule === undefined) {
      throw new Error(
        "configureNodeConnectTransport: an in-fleet https:// transport needs `pathRule`",
      );
    }
    const watcher = await startWatcherSafe(WATCHER_ATTEMPTS);
    if (watcher === null) {
      throw new WorkloadIdentityError(
        `SPIFFE Workload API unavailable after ${WATCHER_ATTEMPTS} attempts; ` +
          `cannot open an in-fleet transport to ${baseUrl}. Pass \`tls\` explicitly ` +
          `if this caller is outside the mesh and the host is outside the fleet.`,
        "workload_api_unavailable",
      );
    }
    tlsSource = () => clientTlsIdentityFor(watcher, pathRule);
  }

  // h2 resolves the identity once, at composition: the session manager owns
  // the session and there is no per-connection hook to re-resolve through. A
  // rotating identity therefore wants httpVersion "1.1" until that lands.
  const h2Identity = httpVersion === "2" && tlsSource ? resolveTlsIdentity(tlsSource) : undefined;

  // No certificate goes over cleartext, nor with a `tls` that holds none. The
  // Workload API identity always holds one. A `pinnedPeer` and an `operatorPeer`
  // send none by design and are admitted: each judges the peer it reaches.
  const { hostname, protocol } = new URL(baseUrl);
  const sendsNoCertificate = (): boolean =>
    operator === undefined &&
    (!isTls || (opts.tls !== undefined && !holdsCertificate(h2Identity ?? resolveTlsIdentity(opts.tls))));
  const refuseUnidentified: Interceptor = (next) => async (req) => {
    const refusal = unidentifiedRefusal(protocol.slice(0, -1), hostname);
    if (refusal !== undefined && sendsNoCertificate()) throw refusal;
    return next(req);
  };

  // HTTP/1.1 pools sockets through an Agent, and a pooled socket the peer has
  // already closed is what turns a healthy call into `write EPIPE`. Own the
  // agent so the failure can name its own cause: a consumer that had to pass
  // one in would be carrying a knob for something the transport already knows.
  // HTTP/2 shares one session between calls; its session manager records, per
  // call, whether the request provably never reached the peer.
  const diagnostics = new ConnectionFactsRecorder();

  const interceptors: Interceptor[] = [
    ...(opts.interceptors ?? []).map(preparationMetadata),
    // After the product interceptors: an identity they set is the one sent.
    makeSdkClientInterceptor(),
    // Outermost of the core interceptors: nothing below it, a rotating
    // stream's legs included, ever reads a keepalive.
    makeStreamKeepaliveInterceptor(),
    ...(opts.session ? [preparationSession(opts.session)] : getToken ? [preparationAuth(getToken)] : []),
    ...(onUnauthorized ? [makeUnauthInterceptor(onUnauthorized)] : []),
    // Ahead of retry: a mutating call carries its default precondition on
    // every attempt, not just the first.
    preparationMetadata(makePreconditionInterceptor({ policyByRpc })),
    preparationBoundary,
    // Outside the retry interceptor: the refusal is this client's own verdict
    // and is never retried.
    refuseUnidentified,
    // Outside the retry interceptor: `isConnectionWriteFailure` matches on the
    // Internal code, so re-coding any earlier would make these unretryable.
    makeConnectionFailureNormalizer(),
    neverRetryingRefusals(makeRetryInterceptor({ policyByRpc, backoff: retry, onRetry })),
    preparationAttempt(getToken, opts.session),
    // Inside the retry interceptor: a failure the policy lets us replay never
    // reaches a caller, so only the ones that actually surface get rewritten.
    makeConnectionDiagnosticsInterceptor(diagnostics),
    // Innermost: it judges the headers as they go on the wire.
    ...(operator ? [operator.guard] : []),
  ];

  const common = {
    baseUrl,
    useBinaryFormat: useBinaryFormat ?? true,
    interceptors,
    acceptCompression: [compressionGzip, compressionBrotli],
    ...(opts.defaultTimeoutMs === undefined
      ? {}
      : { defaultTimeoutMs: opts.defaultTimeoutMs }),
  };

  // Spelled out per version rather than spread: ConnectTransportOptions is a
  // union discriminated on httpVersion, and each arm accepts a different
  // nodeOptions shape (Agent for h1, session options for h2).
  if (httpVersion === "1.1") {
    const agent = createDiagnosticAgent(isTls, diagnostics, tlsSource);
    // A resumed session runs no identity check, so an operator caches none.
    if (operator !== undefined) Object.assign(agent, { maxCachedSessions: 0 });
    return withClose(
      createConnectTransport({
        ...common,
        httpVersion: "1.1",
        nodeOptions: { agent },
      }),
      () => agent.destroy(),
      opts.session,
    );
  }
  const sessionManager = new ObservedHttp2SessionManager(baseUrl, diagnostics, h2Identity);
  return withClose(
    createConnectTransport({ ...common, httpVersion: "2", sessionManager }),
    () => sessionManager.abort(),
    opts.session,
  );
}

function withClose(transport: Transport, release: () => void, session?: SessionSource): ClosableTransport {
  let closed = false;
  return preparedTransport(Object.assign(transport, {
    close(): void {
      if (closed) return;
      closed = true;
      release();
    },
  }), session);
}
export * from "./batch.js";

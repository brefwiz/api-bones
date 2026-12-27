// SPDX-License-Identifier: MIT
//
// In-flight coalescing of identical side-effect-free unary reads.
//
// A page often asks for the same thing from several places at once: two
// components mounting together, a hook and its parent. Each identical call
// joins the one already on the wire instead of opening its own request. This
// holds nothing past the request: the entry is gone the moment the shared call
// settles, so a later call always goes to the network (where a GET read may
// still be answered 304 by the browser cache).
//
// A read already on the wire may predate a change, so it is not joined once
// the reads are retired: by `retireReads`, or by a mutation finishing.

import { clone, create, toBinary, type DescMessage, type DescMethodUnary, type MessageInitShape } from "@bufbuild/protobuf";
import { base64Encode } from "@bufbuild/protobuf/wire";
import { Code, ConnectError, type ContextValues, type Transport, type UnaryResponse } from "@connectrpc/connect";

import { pageShared } from "./page-state.js";
import type { GeneratedMethodPolicy } from "./policy.js";
import { RateLimitedError, rpcIdentity } from "./retry.js";

interface Flight {
  readonly response: Promise<UnaryResponse<DescMessage, DescMessage>>;
  readonly upstream: AbortController;
  callers: number;
  settled: boolean;
}

/** Counts retirements; part of every flight key, and one per page. */
function readEpoch(): { value: number } {
  return pageShared(
    "read-epoch",
    () => ({ value: 0 }),
    (v): v is { value: number } => typeof (v as { value?: unknown } | undefined)?.value === "number",
  );
}

/**
 * Stop later reads from joining a request already on the wire: call it when
 * something changed that such a request may not have seen, before asking
 * again. Callers already waiting keep waiting for their answer. It applies to
 * every transport on the page. A finished mutation sent through the same
 * transport does this itself, so only a change learned of another way (a
 * change notification, another tab, another client) needs the call.
 */
export function retireReads(): void {
  readEpoch().value++;
}

/**
 * Whether a method may share one in-flight request between callers: a unary
 * call the generated policy declares `NO_SIDE_EFFECTS`. A method the policy
 * does not name, or names as anything else, is never shared.
 */
export function coalescibleRead(declared: GeneratedMethodPolicy | undefined): boolean {
  return declared?.procedure === "unary" && declared.idempotency === "NO_SIDE_EFFECTS";
}

function callerHeaders(header: HeadersInit | undefined): Array<[string, string]> {
  // `Headers` iterates sorted by lower-cased name, so equal header sets give
  // equal keys whatever order the caller set them in.
  return [...new Headers(header)];
}

function canceled(signal: AbortSignal): ConnectError {
  const reason: unknown = signal.reason;
  if (reason instanceof ConnectError) return reason;
  const message = reason instanceof Error && reason.message ? reason.message : "request canceled";
  return new ConnectError(message, Code.Canceled, undefined, undefined, reason);
}

function copied<I extends DescMessage, O extends DescMessage>(response: UnaryResponse<I, O>): UnaryResponse<I, O> {
  return {
    ...response,
    header: new Headers(response.header),
    trailer: new Headers(response.trailer),
    message: clone(response.method.output, response.message),
  };
}

function copiedError(error: unknown): unknown {
  if (!(error instanceof ConnectError)) return error;
  if (error instanceof RateLimitedError) {
    return new RateLimitedError(error.retryAfterMs, copiedError(error.cause) as ConnectError);
  }
  const copy = new ConnectError(error.rawMessage, error.code, new Headers(error.metadata), undefined, error.cause);
  copy.details = [...error.details];
  return copy;
}

/**
 * Wrap a transport so that concurrent identical reads share one request.
 *
 * Calls are identical when they name the same method, carry the same encoded
 * request, the same caller headers and timeout, and are made under the same
 * caller identity. `identity` answers that last part; when it returns `null`
 * (no credential is known, or the identity cannot be read) the call is sent on
 * its own. A call carrying
 * context values is sent on its own too: what an interceptor reads from them
 * is the caller's alone.
 *
 * Each caller receives its own copy of the answer or the error. A caller that aborts
 * leaves with `Canceled` while the others keep waiting; the shared request is
 * aborted only once every caller has left, and an aborted request is never
 * joined. A finished call to any other unary method, answered or failed,
 * retires the reads on the wire (see `retireReads`). Streams are passed
 * through untouched.
 */
export function coalesceReads(
  transport: Transport,
  policyByRpc: ReadonlyMap<string, GeneratedMethodPolicy>,
  identity: () => string | null,
): Transport {
  const flights = new Map<string, Flight>();

  const keyOf = <I extends DescMessage, O extends DescMessage>(
    method: DescMethodUnary<I, O>,
    timeoutMs: number | undefined,
    header: HeadersInit | undefined,
    input: MessageInitShape<I>,
  ): string | null => {
    try {
      const who = identity();
      if (who === null) return null;
      const payload = toBinary(method.input, create(method.input, input));
      return JSON.stringify([readEpoch().value, rpcIdentity(method), who, timeoutMs ?? null, callerHeaders(header), base64Encode(payload)]);
    } catch {
      return null;
    }
  };

  function unary<I extends DescMessage, O extends DescMessage>(
    method: DescMethodUnary<I, O>,
    signal: AbortSignal | undefined,
    timeoutMs: number | undefined,
    header: HeadersInit | undefined,
    input: MessageInitShape<I>,
    contextValues?: ContextValues,
  ): Promise<UnaryResponse<I, O>> {
    const alone = () => transport.unary(method, signal, timeoutMs, header, input, contextValues);
    // Failed or not, a call that is not a shared read may have changed what a read on the wire saw.
    if (!coalescibleRead(policyByRpc.get(rpcIdentity(method)))) return alone().finally(retireReads);
    const key = contextValues === undefined && !signal?.aborted ? keyOf(method, timeoutMs, header, input) : null;
    if (key === null) return alone();

    let flight = flights.get(key);
    if (!flight) {
      const upstream = new AbortController();
      const started: Flight = {
        response: transport.unary(method, upstream.signal, timeoutMs, header, input) as Promise<
          UnaryResponse<DescMessage, DescMessage>
        >,
        upstream,
        callers: 0,
        settled: false,
      };
      const done = () => {
        started.settled = true;
        if (flights.get(key) === started) flights.delete(key);
      };
      // Settling removes the entry; nothing is kept past the request. The
      // rejection handler also keeps a request every caller left from
      // surfacing as unhandled.
      started.response.then(done, done);
      flights.set(key, started);
      flight = started;
    }
    const joined = flight;
    joined.callers++;
    const shared = joined.response as unknown as Promise<UnaryResponse<I, O>>;

    return new Promise<UnaryResponse<I, O>>((resolve, reject) => {
      // Added with `once`, and only ever on a signal that exists.
      const onAbort = () => {
        const aborted = signal as AbortSignal;
        joined.callers--;
        if (joined.callers === 0 && !joined.settled) {
          if (flights.get(key) === joined) flights.delete(key);
          joined.upstream.abort(aborted.reason);
        }
        reject(canceled(aborted));
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      // After an abort the promise is already rejected, so settling it again changes nothing.
      const stopListening = () => signal?.removeEventListener("abort", onAbort);
      shared.then(
        (response) => {
          stopListening();
          resolve(copied(response));
        },
        (error: unknown) => {
          stopListening();
          reject(copiedError(error));
        },
      );
    });
  }

  return {
    unary,
    stream(method, signal, timeoutMs, header, input, contextValues) {
      return transport.stream(method, signal, timeoutMs, header, input, contextValues);
    },
  };
}

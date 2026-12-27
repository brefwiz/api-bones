// SPDX-License-Identifier: MIT
//
// The mark of this client's own refusal of a peer or a request, which is never
// retried. The TypeScript half of `LocalPeerRefusal`. Node alone raises one, so
// the retry pipeline a browser page bundles carries none of this.

import type { Interceptor } from "@connectrpc/connect";

const LOCAL = Symbol("api-bones.local-refusal");

export function localRefusal<E extends Error>(error: E): E {
  return Object.defineProperty(error, LOCAL, { value: true });
}

/** Whether `failure`, or a cause under it, is marked. */
function isLocalRefusal(failure: unknown): boolean {
  for (let node = failure, depth = 0; node instanceof Error && depth < 10; node = (node as { cause?: unknown }).cause, depth++) {
    if (LOCAL in node) return true;
  }
  return false;
}

/** A marked failure on its way through a retry pipeline, which replays a `ConnectError` alone. */
class Carried extends Error {
  constructor(readonly refusal: unknown) {
    super("local refusal");
  }
}

/** `retry`, passed over by every marked failure. */
export function neverRetryingRefusals(retry: Interceptor): Interceptor {
  return (next) => {
    const retried = retry(async (req) => {
      try {
        return await next(req);
      } catch (failure) {
        throw isLocalRefusal(failure) ? new Carried(failure) : failure;
      }
    });
    return async (req) => {
      try {
        return await retried(req);
      } catch (failure) {
        throw failure instanceof Carried ? failure.refusal : failure;
      }
    };
  };
}

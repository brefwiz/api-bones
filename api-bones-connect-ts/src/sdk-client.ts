// SPDX-License-Identifier: MIT
// The client identity every transport of this package states on its requests.
// The value is self-reported: a server never authorizes on it.

import type { Interceptor } from "@connectrpc/connect";

import { SDK_CLIENT_NODE } from "./generated/package-version.generated.js";

export const SDK_HEADER = "x-client-sdk";

/**
 * Sets the client identity of this package on a Node request that carries
 * none, so a value a product interceptor set is the one sent. No product core
 * is known here, so both version slots are this package's.
 */
export function makeSdkClientInterceptor(): Interceptor {
  return (next) => (request) => {
    if (!request.header.has(SDK_HEADER)) request.header.set(SDK_HEADER, SDK_CLIENT_NODE);
    return next(request);
  };
}

// SPDX-License-Identifier: MIT
import type { Transport } from "@connectrpc/connect";
import { createConnectTransport } from "@connectrpc/connect-web";
import { setWorldConstructor, World } from "@cucumber/cucumber";

import { makeRetryInterceptor } from "@brefwiz/api-bones-connect";

type Retry = ReturnType<typeof makeRetryInterceptor>;

/** A transport over a retry interceptor: a new one, or `retry` to share its state. */
export function throttleTransport(
  baseUrl: string,
  onRetry?: () => void,
  retry: Retry = makeRetryInterceptor({ policyByRpc: new Map(), onRetry }),
): { retry: Retry; transport: Transport } {
  return { retry, transport: createConnectTransport({ baseUrl, useBinaryFormat: true, interceptors: [retry] }) };
}

/** The world of the retry budget steps: a transport and the retry state it calls under. */
export class RetryWorld extends World {
  throttled!: { retry: ReturnType<typeof makeRetryInterceptor>; transport: Transport };

  throttle(baseUrl: string, onRetry: () => void): void {
    this.throttled = throttleTransport(baseUrl, onRetry);
  }
}

setWorldConstructor(RetryWorld);

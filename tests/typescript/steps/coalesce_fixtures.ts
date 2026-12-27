// SPDX-License-Identifier: MIT
/**
 * Policy and a held-open server shared by the step lane and the unit tests for
 * the browser transport's in-flight read sharing. Nothing here imports a
 * protobuf or Connect runtime, so either runner resolves it with its own.
 */

const method = (rpc: string, extra: object = {}) => ({
  rpc: `/pkg.v1.SessionService/${rpc}`,
  procedure: "unary",
  idempotency: "NO_SIDE_EFFECTS",
  browserCache: { scope: "NO_STORE", maxAgeSeconds: 0 },
  sensitivity: "SENSITIVE",
  maxEncodedUrlBytes: 4096,
  ...extra,
});

/**
 * `GetDay` is a sensitive read (sent as POST), `GetWeek` a cacheable read
 * (sent as GET), `PutDay` a retry-safe write and `Book` an undeclared one.
 */
export const coalescePolicy = {
  schemaVersion: 1,
  methods: [
    method("GetDay"),
    method("GetWeek", {
      browserCache: { scope: "PRIVATE", maxAgeSeconds: 0 },
      sensitivity: "NON_SENSITIVE",
    }),
    method("PutDay", { idempotency: "IDEMPOTENT" }),
    method("Book", { idempotency: "UNSPECIFIED", sensitivity: "UNSPECIFIED" }),
  ],
};

export interface Received {
  method: string;
  httpMethod: string;
  headers: Headers;
  signal: AbortSignal | undefined;
}

/** A `google.protobuf.StringValue` holding `value`, encoded by hand. */
function stringValue(value: string): Uint8Array {
  const bytes = new TextEncoder().encode(value);
  if (bytes.length > 127) throw new Error("answer too long for a one-byte length");
  return new Uint8Array([0x0a, bytes.length, ...bytes]);
}

/**
 * A server that records every request and holds each answer until `release()`.
 * A request whose signal aborts fails as a browser fetch does. `refuse` makes
 * the held answers a `not_found` refusal instead, and `throttle` a rate-limit
 * refusal naming its wait. `encode` turns the answer
 * into the response body of the named method; by default every method answers
 * a `google.protobuf.StringValue`.
 */
export function heldServer(
  answer = "answer",
  encode: (method: string, answer: string) => Uint8Array = (_method, text) => stringValue(text),
) {
  const received: Received[] = [];
  let open!: () => void;
  let gate = new Promise<void>((resolve) => (open = resolve));
  let refusing = false;
  let retryAfter: number | undefined;
  const prompt = new Set<string>();
  const refusedAtOnce = new Set<string>();
  const fetch: typeof globalThis.fetch = (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const signal = init?.signal ?? undefined;
    const method = new URL(url, "https://unused.invalid").pathname.split("/").pop() ?? "";
    received.push({
      method,
      httpMethod: init?.method ?? "GET",
      headers: new Headers(init?.headers),
      signal,
    });
    return new Promise<Response>((resolve, reject) => {
      const abort = () => reject(new DOMException("The operation was aborted.", "AbortError"));
      if (signal?.aborted) return abort();
      signal?.addEventListener("abort", abort, { once: true });
      void (prompt.has(method) ? Promise.resolve() : gate).then(() =>
        resolve(
          retryAfter !== undefined
            ? new Response(JSON.stringify({ code: "resource_exhausted", message: "slow down" }), {
                status: 429,
                headers: { "content-type": "application/json", "retry-after": String(retryAfter) },
              })
            : refusing || refusedAtOnce.has(method)
            ? new Response(JSON.stringify({ code: "not_found", message: "no such day" }), {
                status: 404,
                headers: { "content-type": "application/json" },
              })
            : new Response(encode(method, answer), {
                status: 200,
                headers: { "content-type": "application/proto", "x-answer": answer },
              }),
        ),
      );
    });
  };
  return {
    received,
    fetch,
    refuse() {
      refusing = true;
    },
    /** Refuse the held answers for rate limiting, naming a wait of `seconds`. */
    throttle(seconds: number) {
      retryAfter = seconds;
    },
    /** Answer requests of `method` without holding them. */
    answerAtOnce(method: string) {
      prompt.add(method);
    },
    /** Refuse requests of `method` without holding them. */
    refuseAtOnce(method: string) {
      prompt.add(method);
      refusedAtOnce.add(method);
    },
    /** Let every held and future request answer. */
    release() {
      open();
    },
    /** Let every held and future request answer once queued calls had their turn. */
    releaseSoon() {
      const now = open;
      void settle().then(now);
    },
    /** Hold future requests again. */
    hold() {
      gate = new Promise<void>((resolve) => (open = resolve));
    },
  };
}

/** Let queued promise callbacks and timers run. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await new Promise((resolve) => setTimeout(resolve, 0));
}

/** Have each of `readers` give up, in order, once queued calls had their turn. */
export function abortSoon(readers: AbortController[]): void {
  void settle().then(() => {
    for (const reader of readers) reader.abort();
  });
}

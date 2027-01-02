// SPDX-License-Identifier: MIT
import { create, fromBinary, toBinary } from "@bufbuild/protobuf";
import { ROOT_CONTEXT, context, createContextKey } from "@opentelemetry/api";
import { AsyncLocalStorageContextManager } from "@opentelemetry/context-async-hooks";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BonesError, JsSpanSink, RUNTIME_BOUNDARY, hostOf, installHostIoDefaults, mapCallError, pageOrigin, sourceRefusal, type Credential, type CredentialAsk, type KeyValueStore, type SdkSession } from "../src/index.js";
import { CallErrorSchema, CredentialAnswerSchema, type CallError } from "../src/generated/bones/sdk/v1/boundary_pb.js";
import { PlanRequirementKind } from "../src/generated/bones/v1/plan_requirement_pb.js";

const alice: Credential = { subject: "alice", org: "acme", headers: { authorization: "Bearer a" } };

/** What the host answered, as the core decodes it. */
const answered = (bytes: Uint8Array) => fromBinary(CredentialAnswerSchema, bytes).answer;

async function ask(session: SdkSession, refresh: boolean, signal: AbortSignal = new AbortController().signal): Promise<Uint8Array> {
  const read = hostOf(session, new JsSpanSink()).credential;
  if (read === undefined) throw new Error("the host has no credential");
  return read(refresh, signal);
}

describe("RUNTIME_BOUNDARY", () => {
  it("is the boundary version this runtime speaks", () => {
    expect(RUNTIME_BOUNDARY).toBe(3);
  });
});

describe("hostOf", () => {
  it("starts a span in the context the host was made in, whoever polls the core", () => {
    context.setGlobalContextManager(new AsyncLocalStorageContextManager().enable());
    try {
      const owner = createContextKey("owner");
      const seen: unknown[] = [];
      const sink = new JsSpanSink();
      vi.spyOn(sink, "start").mockImplementation(() => {
        seen.push(context.active().getValue(owner));
        return new Uint8Array();
      });
      const host = context.with(ROOT_CONTEXT.setValue(owner, "maker"), () => hostOf({ credential: "anonymous" }, sink));
      host.start(new Uint8Array());
      context.with(ROOT_CONTEXT.setValue(owner, "poller"), () => host.start(new Uint8Array()));
      expect(seen).toEqual(["maker", "maker"]);
    } finally {
      context.disable();
    }
  });

  it("is anonymous without a credential when the session is", () => {
    const host = hostOf({ credential: "anonymous" }, new JsSpanSink());
    expect(host.anonymous).toBe(true);
    expect(host.credential).toBeUndefined();
  });

  it("hands the core the client identity a session names, and null when it names none", () => {
    const clientIdentity = { chainPem: "chain", keyPem: "key", trustPem: "trust", peerSpiffeIds: ["spiffe://acme/api", "spiffe://acme/api-next"] };
    expect(hostOf({ credential: "anonymous", clientIdentity }, new JsSpanSink()).clientIdentity).toBe(clientIdentity);
    expect(hostOf({ credential: "anonymous" }, new JsSpanSink()).clientIdentity).toBeNull();
    const serverTrust = { trustPem: "trust", serverSpiffeId: "spiffe://acme/api" };
    const host = hostOf({ credential: "anonymous", serverTrust }, new JsSpanSink());
    expect(host.clientIdentity).toStrictEqual({ trustPem: "trust", serverSpiffeId: "spiffe://acme/api" });
    expect(host).not.toHaveProperty("serverTrust");
    expect(() => hostOf({ credential: "anonymous", serverTrust, clientIdentity }, new JsSpanSink())).toThrow(/without a client identity/);
  });

  it("states a server trust naming no server ID as a server trust, with every member it was given", () => {
    const host = hostOf({ credential: "anonymous", serverTrust: { trustPem: "trust" } }, new JsSpanSink());
    expect(host.clientIdentity).toStrictEqual({ trustPem: "trust", serverSpiffeId: undefined });
    class Configured {
      readonly trustPem = "trust";
      get serverSpiffeId(): string {
        return "spiffe://acme/api";
      }
    }
    const configured = hostOf({ credential: "anonymous", serverTrust: new Configured() }, new JsSpanSink());
    expect(configured.clientIdentity).toStrictEqual({ trustPem: "trust", serverSpiffeId: "spiffe://acme/api" });
    const inherited = Object.assign(Object.create({ serverSpiffeId: "spiffe://acme/api" }) as object, { trustPem: "trust" });
    expect(hostOf({ credential: "anonymous", serverTrust: inherited }, new JsSpanSink()).clientIdentity).toStrictEqual({ trustPem: "trust", serverSpiffeId: "spiffe://acme/api" });
    const unset = { trustPem: "trust", serverSpiffeId: undefined };
    expect(() => hostOf({ credential: "anonymous", serverTrust: unset }, new JsSpanSink())).toThrow(/leave the member out/);
    const misspelled = { trustPem: "trust", serverSpiffeID: "spiffe://acme/api" };
    expect(hostOf({ credential: "anonymous", serverTrust: misspelled }, new JsSpanSink()).clientIdentity).toStrictEqual({ ...misspelled, serverSpiffeId: undefined });
    expect(hostOf({ credential: "anonymous", serverTrust: { trustPem: "trust", serverSpiffeId: "" } }, new JsSpanSink()).clientIdentity).toStrictEqual({ trustPem: "trust", serverSpiffeId: "" });
  });

  it("forwards the session's locale source, or null when it names none", () => {
    let picked: string | null = "fr";
    const host = hostOf({ credential: "anonymous", locale: () => picked }, new JsSpanSink());
    expect(host.locale?.()).toBe("fr");
    picked = null;
    expect(host.locale?.()).toBeNull();
    expect(hostOf({ credential: "anonymous" }, new JsSpanSink()).locale).toBeNull();
  });

  it("answers the credential of the session, passing it the ask", async () => {
    const seen: CredentialAsk[] = [];
    const signal = new AbortController().signal;
    const bytes = await ask(
      {
        credential: async (request) => {
          seen.push(request);
          return alice;
        },
      },
      true,
      signal,
    );
    expect(seen).toEqual([{ refresh: true, signal }]);
    expect(seen[0]?.signal).toBe(signal);
    const answer = answered(bytes);
    expect(answer.case).toBe("credential");
    expect(answer.case === "credential" ? [answer.value.subject, answer.value.org, answer.value.headers] : undefined).toEqual([
      "alice",
      "acme",
      { authorization: "Bearer a" },
    ]);
  });

  it("answers the credential in full on every read, whatever it answered before", async () => {
    let current = alice;
    const read = hostOf({ credential: async () => current }, new JsSpanSink()).credential!;
    const signal = new AbortController().signal;
    const subjects = async (refresh: boolean) => {
      const answer = answered(await read(refresh, signal));
      expect(answer.case).toBe("credential");
      return answer.case === "credential" ? [answer.value.subject, answer.value.org, answer.value.headers] : undefined;
    };
    expect(await subjects(false)).toEqual(["alice", "acme", { authorization: "Bearer a" }]);
    expect(await subjects(false)).toEqual(["alice", "acme", { authorization: "Bearer a" }]);
    expect(await subjects(true)).toEqual(["alice", "acme", { authorization: "Bearer a" }]);
    current = { subject: "bob", org: "other", headers: { authorization: "Bearer b" } };
    expect(await subjects(false)).toEqual(["bob", "other", { authorization: "Bearer b" }]);
  });

  it("keeps no state: an aborted read leaves nothing for the next one", async () => {
    let current = alice;
    const controller = new AbortController();
    const host = hostOf(
      {
        credential: async ({ signal }) => {
          const answer = current;
          if (signal.aborted) throw new Error("aborted");
          return answer;
        },
      },
      new JsSpanSink(),
    );
    const read = host.credential!;
    controller.abort();
    await expect(read(false, controller.signal)).rejects.toThrow("aborted");
    current = { ...alice, headers: { authorization: "Bearer b" } };
    const next = answered(await read(false, new AbortController().signal));
    expect(next.case).toBe("credential");
    expect(next.case === "credential" ? next.value.headers : undefined).toEqual({ authorization: "Bearer b" });
  });

  it("serves several clients from one session, each answered the credential", async () => {
    const session: SdkSession = { credential: async () => alice };
    const first = hostOf(session, new JsSpanSink()).credential!;
    const second = hostOf(session, new JsSpanSink()).credential!;
    const signal = new AbortController().signal;
    expect(answered(await first(false, signal)).case).toBe("credential");
    expect(answered(await second(false, signal)).case).toBe("credential");
    expect(answered(await first(false, signal)).case).toBe("credential");
  });

  it("rejects when the credential source rejects, so the core fails the call closed", async () => {
    const failure = new Error("token endpoint down");
    await expect(ask({ credential: async () => Promise.reject(failure) }, false)).rejects.toBe(failure);
  });

  it("tells the session of an unauthenticated refusal, and ignores it when the session has no listener", () => {
    const told: string[] = [];
    hostOf({ credential: "anonymous", onUnauthenticated: () => told.push("told") }, new JsSpanSink()).unauthenticated();
    expect(told).toEqual(["told"]);
    expect(() => hostOf({ credential: "anonymous" }, new JsSpanSink()).unauthenticated()).not.toThrow();
  });

  it("hands the spans to the sink", () => {
    const calls: Array<[string, Uint8Array]> = [];
    const sink = {
      start: (bytes: Uint8Array) => {
        calls.push(["start", bytes]);
        return new Uint8Array([1]);
      },
      end: (bytes: Uint8Array) => void calls.push(["end", bytes]),
    } as unknown as JsSpanSink;
    const host = hostOf({ credential: "anonymous" }, sink);
    const opened = new Uint8Array([9]);
    expect(host.start(opened)).toEqual(new Uint8Array([1]));
    host.end(new Uint8Array([8]));
    expect(calls).toEqual([
      ["start", opened],
      ["end", new Uint8Array([8])],
    ]);
  });
});

describe("pageOrigin", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is the origin of the page", () => {
    vi.stubGlobal("location", { origin: "https://app.example.test" });
    expect(pageOrigin()).toBe("https://app.example.test");
  });

  it.each([[undefined], [""], ["null"]])("is refused as invalid_argument when the page has no origin (%s)", (origin) => {
    if (origin === undefined) vi.stubGlobal("location", undefined);
    else vi.stubGlobal("location", { origin });
    let refusal: unknown;
    try {
      pageOrigin();
    } catch (error) {
      refusal = error;
    }
    expect(refusal).toBeInstanceOf(BonesError);
    expect(refusal).toMatchObject({
      code: "VALIDATION_FAILED",
      emitter: "bones",
      platform: "VALIDATION_FAILED",
      connectCode: "invalid_argument",
      message: "no page origin; pass baseUrl",
    });
  });
});

describe("hostOf host I/O", () => {
  const memory = (): KeyValueStore => {
    const items = new Map<string, string>();
    return {
      getItem: (key) => items.get(key) ?? null,
      setItem: (key, value) => void items.set(key, value),
      removeItem: (key) => void items.delete(key),
    };
  };
  afterEach(() => installHostIoDefaults({}));

  it("has no store, channel or resume signal when the entry supplies no default", () => {
    const host = hostOf({ credential: "anonymous" }, new JsSpanSink());
    expect([host.durableStore, host.tabStore, host.channel, host.onResume, host.navigate]).toEqual([null, null, null, null, null]);
  });

  it("takes the default of the entry for an omitted member, the caller's for a named one and none for null", () => {
    const fallback = memory();
    const own = memory();
    installHostIoDefaults({ durableStore: fallback, tabStore: fallback });
    const host = hostOf({ credential: "anonymous", hostIo: { durableStore: own, tabStore: null } }, new JsSpanSink());
    expect(host.durableStore).toBe(own);
    expect(host.tabStore).toBeNull();
    expect(hostOf({ credential: "anonymous" }, new JsSpanSink()).durableStore).toBe(fallback);
  });
});

describe("sourceRefusal", () => {
  const init = { code: "GRANT_MISSING", emitter: "widgets", platform: "FORBIDDEN", connectCode: "permission_denied", message: "no grant" } as const;

  /** The refusal the host answered for a source that threw `thrown`. */
  async function refusalOf(thrown: unknown): Promise<CallError> {
    const answer = answered(await ask({ credential: () => Promise.reject(thrown) }, false));
    if (answer.case !== "refusal") throw new Error(`answered ${answer.case}`);
    return answer.value;
  }

  it("is answered as the refusal arm, with what an error built in TypeScript holds beside its call", async () => {
    const at = new Date("2026-01-02T03:04:05Z");
    const error = new BonesError({
      ...init,
      args: { scope: "read", limit: 3n, ratio: 0.5, until: at },
      retryAfterMs: 1500,
      violations: [{ field: "/name", message: "too short", rule: "min_length", args: { min: 2n } }],
    });
    const refusal = await refusalOf(sourceRefusal(error));
    expect(refusal).toMatchObject(init);
    expect(refusal.retryAfter).toMatchObject({ seconds: 1n, nanos: 500_000_000 });
    const revived = mapCallError(toBinary(CallErrorSchema, refusal));
    expect(revived).toBeInstanceOf(BonesError);
    expect((revived as BonesError).args).toStrictEqual(error.args);
    expect((revived as BonesError).violations).toStrictEqual(error.violations);
  });

  it("leaves the error it was given unchanged and makes a new wrapper each time", async () => {
    const error = new BonesError({ ...init, args: { scope: "read" } });
    const first = sourceRefusal(error);
    expect(first).not.toBe(error);
    expect(sourceRefusal(error)).not.toBe(first);
    await refusalOf(first);
    expect(error.call.args).toStrictEqual({});
  });

  it("states the call of an error the core built, without its page failure", async () => {
    const call = create(CallErrorSchema, { ...init, infos: [{ code: "GRANT_MISSING", emitter: "widgets" }], page: { deliveredPages: 2 } });
    const refusal = await refusalOf(sourceRefusal(new BonesError({ ...init, call })));
    expect(refusal.infos).toHaveLength(1);
    expect(refusal.page).toBeUndefined();
    expect(refusal.wire).toBeUndefined();
  });

  it("keeps an unreadable plan requirement, so no wait is taken to cure the refusal", async () => {
    const limited = { ...init, platform: "RATE_LIMITED", connectCode: "resource_exhausted" };
    const call = create(CallErrorSchema, { ...limited, planRequirement: { kind: PlanRequirementKind.UNSPECIFIED } });
    const refusal = await refusalOf(sourceRefusal(new BonesError({ ...limited, call })));
    expect(refusal.planRequirement?.kind).toBe(PlanRequirementKind.UNSPECIFIED);
  });

  it("is the only throw answered: anything else stays a rejection, a BonesError included", async () => {
    for (const thrown of [new BonesError(init), new Error("signed out"), null, "signed out"]) {
      await expect(ask({ credential: () => Promise.reject(thrown) }, false)).rejects.toBe(thrown);
    }
  });

  it("passes the bytes of a credential object through unread", async () => {
    const bytes = new Uint8Array([1, 2, 3]);
    const credential = { [Symbol.for("@brefwiz/api-bones-sdk/credential-answer")]: () => Promise.resolve(bytes) };
    expect(await ask({ credential: credential as unknown as SdkSession["credential"] }, false)).toBe(bytes);
  });
});

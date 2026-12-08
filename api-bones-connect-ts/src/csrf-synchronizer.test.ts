// SPDX-License-Identifier: MIT
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { Code } from "@connectrpc/connect";
import { afterEach, describe, expect, it, vi } from "vitest";

import { descriptors, policy, SYNC } from "../../tests/typescript/steps/csrf_fixtures.ts";
import { configureConnectTransport, forgetCsrfSynchronizer } from "./web.js";

const { unary, watch } = descriptors(StringValueSchema, EmptySchema);

type Answer = { status: number; token?: string; code?: string };

/** A BFF stand-in: answers in order and records the synchronizer each call sent. */
function bff(answers: Answer[], sentTokens: Array<string | null> = []): typeof fetch {
  let i = 0;
  return async (_input, init) => {
    sentTokens.push(new Headers(init?.headers).get(SYNC));
    const answer = answers[Math.min(i++, answers.length - 1)];
    const headers: Record<string, string> = {
      "content-type": answer.status === 200 ? "application/proto" : "application/json",
    };
    if (answer.token) headers[SYNC] = answer.token;
    const body =
      answer.status === 200
        ? new Uint8Array()
        : JSON.stringify({ code: answer.code ?? "permission_denied", message: "csrf" });
    return new Response(body, { status: answer.status, headers });
  };
}

function transportFor(origin: string, fetch: typeof globalThis.fetch) {
  return configureConnectTransport({
    baseUrl: `${origin}/app`,
    profile: "webapp",
    policy,
    fetch,
  });
}

const call = (t: ReturnType<typeof transportFor>, name = "Book") =>
  t.unary(unary(name), undefined, undefined, undefined, { value: "x" });

describe("csrf synchronizer", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("attaches the token a session-establishing response carried to the next POST", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor("https://a.example.com", bff([{ status: 200, token: "t1" }, { status: 200 }], sent));
    await call(t, "SignIn");
    await call(t);
    expect(sent).toEqual([null, "t1"]);
  });

  it("retries once with the fresh token when refused for a stale one", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://b.example.com",
      bff([{ status: 200, token: "old" }, { status: 403, token: "new" }, { status: 200 }, { status: 200 }], sent),
    );
    await call(t, "SignIn");
    await call(t);
    expect(sent).toEqual([null, "old", "new"]);
    await call(t);
    expect(sent[3]).toBe("new");
  });

  it("does not retry when the refusal carries the token that was sent", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://c.example.com",
      bff([{ status: 200, token: "same" }, { status: 403, token: "same" }], sent),
    );
    await call(t, "SignIn");
    await expect(call(t)).rejects.toMatchObject({ code: Code.PermissionDenied });
    expect(sent).toEqual([null, "same"]);
  });

  it("does not retry a refusal that carries no token", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor("https://d.example.com", bff([{ status: 403 }], sent));
    await expect(call(t)).rejects.toMatchObject({ code: Code.PermissionDenied });
    expect(sent).toHaveLength(1);
  });

  it("retries at most once", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://e.example.com",
      bff([{ status: 403, token: "n1" }, { status: 403, token: "n2" }], sent),
    );
    await expect(call(t)).rejects.toMatchObject({ code: Code.PermissionDenied });
    expect(sent).toEqual([null, "n1"]);
  });

  it("shares the token between transports on one origin only", async () => {
    const first: Array<string | null> = [];
    const second: Array<string | null> = [];
    const other: Array<string | null> = [];
    await call(transportFor("https://f.example.com", bff([{ status: 200, token: "shared" }], first)), "SignIn");
    await call(transportFor("https://f.example.com", bff([{ status: 200 }], second)));
    await call(transportFor("https://g.example.com", bff([{ status: 200 }], other)));
    expect(second).toEqual(["shared"]);
    expect(other).toEqual([null]);
  });

  it("shares a synchronizer across independent package copies only for its BFF origin", async () => {
    vi.resetModules();
    const copyA = await import("./web.js");
    vi.resetModules();
    const copyB = await import("./web.js");
    expect(copyA.configureConnectTransport).not.toBe(copyB.configureConnectTransport);
    const origin = "https://bundled-copy.example.com";
    const token = crypto.randomUUID();
    const options = (base: string, fetch: typeof globalThis.fetch) => ({
      baseUrl: `${base}/app`, profile: "webapp" as const, policy, fetch,
    });
    await call(copyA.configureConnectTransport(options(origin, bff([{ status: 200, token }]))), "SignIn");
    const same: Array<string | null> = [];
    await call(copyB.configureConnectTransport(options(origin, bff([{ status: 200 }], same))));
    const other: Array<string | null> = [];
    await call(copyB.configureConnectTransport(options("https://bundled-other.example.com", bff([{ status: 200 }], other))));
    expect(same).toEqual([token]);
    expect(other).toEqual([null]);
  });

  it("never retries a stream", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor("https://h.example.com", bff([{ status: 403, token: "fresh" }], sent));
    await expect(
      t.stream(watch(), undefined, undefined, undefined, (async function* () {
        yield { value: "x" };
      })()),
    ).rejects.toMatchObject({ code: Code.PermissionDenied });
    expect(sent).toHaveLength(1);
  });

  it("keeps the token off the public lane", async () => {
    const sent: Array<string | null> = [];
    const t = configureConnectTransport({
      baseUrl: "https://i.example.com/app",
      profile: "webapp",
      policy,
      fetch: bff([{ status: 200, token: "t1" }, { status: 200 }], sent),
    });
    await call(t, "SignIn");
    await t.unary(
      unary("GetWeek"),
      undefined,
      undefined,
      undefined,
      { value: "x" },
    );
    expect(sent).toEqual([null, null]);
  });

  it("does not retry a non-PermissionDenied failure that carries a new token", async () => {
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://j.example.com",
      bff([{ status: 200, token: "old" }, { status: 401, code: "unauthenticated", token: "new" }], sent),
    );
    await call(t, "SignIn");
    await expect(call(t)).rejects.toMatchObject({ code: Code.Unauthenticated });
    expect(sent).toEqual([null, "old"]);
  });

  it("does not retry when a product interceptor set the token the refusal echoes", async () => {
    const sent: Array<string | null> = [];
    const t = configureConnectTransport({
      baseUrl: "https://k.example.com/app",
      profile: "webapp",
      policy,
      fetch: bff([{ status: 403, token: "mine" }], sent),
      interceptors: [
        (next) => (req) => {
          req.header.set("X-CSRF-Token", "mine");
          return next(req);
        },
      ],
    });
    await expect(call(t)).rejects.toMatchObject({ code: Code.PermissionDenied });
    expect(sent).toEqual(["mine"]);
  });

  const page = (origin: string) => {
    vi.stubGlobal("location", { href: `${origin}/`, origin });
    vi.stubGlobal("document", {
      querySelector: () => ({ getAttribute: () => "from-meta" }),
    });
  };

  it("falls back to the page meta token when none is stored, and a stored token wins", async () => {
    page("https://l.example.com");
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://l.example.com",
      bff([{ status: 200, token: "stored" }, { status: 200 }, { status: 200 }], sent),
    );
    await call(t, "SignIn");
    await call(t);
    expect(sent).toEqual(["from-meta", "stored"]);
  });

  it("never sends the page meta token to another origin", async () => {
    page("https://page.example.com");
    const sent: Array<string | null> = [];
    await call(transportFor("https://elsewhere.example.com", bff([{ status: 200 }], sent)));
    expect(sent).toEqual([null]);
  });
});

describe("csrf synchronizer persistence", () => {
  const memoryStorage = () => {
    const m = new Map<string, string>();
    return {
      m,
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    };
  };
  afterEach(() => vi.unstubAllGlobals());

  it("first call carries the persisted token; stale one is replayed once and the new one persisted", async () => {
    const store = memoryStorage();
    vi.stubGlobal("sessionStorage", store);
    const origin = "https://persist1.example.com";
    store.m.set(`brefwiz.csrf-synchronizer:${origin}`, "stored");
    const sent: Array<string | null> = [];
    const t = transportFor(origin, bff([{ status: 403, token: "fresh" }, { status: 200 }], sent));
    await call(t);
    expect(sent).toEqual(["stored", "fresh"]);
    expect(store.m.get(`brefwiz.csrf-synchronizer:${origin}`)).toBe("fresh");
  });

  it("first call carries a fresh page's persisted token without a refusal", async () => {
    const store = memoryStorage();
    vi.stubGlobal("sessionStorage", store);
    const origin = "https://persist2.example.com";
    store.m.set(`brefwiz.csrf-synchronizer:${origin}`, "stored");
    const sent: Array<string | null> = [];
    await call(transportFor(origin, bff([{ status: 200 }], sent)));
    expect(sent).toEqual(["stored"]);
  });

  it("falls back to memory when storage throws", async () => {
    const boom = () => { throw new Error("denied"); };
    vi.stubGlobal("sessionStorage", { getItem: boom, setItem: boom, removeItem: boom });
    const sent: Array<string | null> = [];
    const t = transportFor("https://persist3.example.com", bff([{ status: 200, token: "m1" }, { status: 200 }], sent));
    await call(t, "SignIn");
    await call(t);
    expect(sent).toEqual([null, "m1"]);
  });

  it("forget clears memory and storage", async () => {
    const store = memoryStorage();
    vi.stubGlobal("sessionStorage", store);
    const origin = "https://persist4.example.com";
    const sent: Array<string | null> = [];
    const t = transportFor(origin, bff([{ status: 200, token: "k" }, { status: 200 }], sent));
    await call(t, "SignIn");
    expect(store.m.get(`brefwiz.csrf-synchronizer:${origin}`)).toBe("k");
    forgetCsrfSynchronizer(`${origin}/app`);
    expect(store.m.size).toBe(0);
    await call(t);
    expect(sent).toEqual([null, null]);
  });
});

describe("csrf synchronizer after a revoked session", () => {
  afterEach(() => vi.unstubAllGlobals());

  const tabStore = () => {
    const m = new Map<string, string>();
    vi.stubGlobal("sessionStorage", {
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    });
    return m;
  };
  const revoked = { status: 401, code: "unauthenticated" };

  it("sends the token the refusal handed back on the next call", async () => {
    const store = tabStore();
    const origin = "https://revoked1.example.com";
    const sent: Array<string | null> = [];
    const t = transportFor(
      origin,
      bff([{ status: 200, token: "old" }, { ...revoked, token: "back" }, { status: 200 }], sent),
    );
    await call(t, "SignIn");
    await expect(call(t)).rejects.toMatchObject({ code: Code.Unauthenticated });
    expect(store.get(`brefwiz.csrf-synchronizer:${origin}`)).toBe("back");
    await call(t);
    expect(sent).toEqual([null, "old", "back"]);
  });

  it("drops the token when the refusal hands none back", async () => {
    const store = tabStore();
    const sent: Array<string | null> = [];
    const t = transportFor(
      "https://revoked2.example.com",
      bff([{ status: 200, token: "old" }, revoked, { status: 200 }], sent),
    );
    await call(t, "SignIn");
    await expect(call(t)).rejects.toMatchObject({ code: Code.Unauthenticated });
    expect(store.size).toBe(0);
    await call(t);
    expect(sent).toEqual([null, "old", null]);
  });

  it("lets the session refresh through after a revocation", async () => {
    tabStore();
    const sent: Array<string | null> = [];
    const answers = bff([{ status: 200, token: "old" }, { ...revoked, token: "back" }], sent);
    const refreshGate: typeof fetch = async (input, init) => {
      if (!String(input).endsWith("/Refresh")) return answers(input, init);
      const token = new Headers(init?.headers).get(SYNC);
      sent.push(token);
      return token === "back"
        ? new Response(new Uint8Array(), { status: 200, headers: { "content-type": "application/proto" } })
        : new Response(JSON.stringify({ code: "permission_denied", message: "csrf" }), {
            status: 403,
            headers: { "content-type": "application/json" },
          });
    };
    const t = transportFor("https://revoked3.example.com", refreshGate);
    await call(t, "SignIn");
    await expect(call(t)).rejects.toMatchObject({ code: Code.Unauthenticated });
    await call(t, "Refresh");
    expect(sent).toEqual([null, "old", "back"]);
  });
});

// SPDX-License-Identifier: MIT
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SdkChannel, SdkHost } from "../src/session.js";

type Listener = (event: { persisted?: boolean }) => void;

/** A minimal event target that records what is registered and lets a test dispatch. */
function target() {
  const listeners = new Map<string, Set<Listener>>();
  return {
    listeners,
    addEventListener: (type: string, listener: Listener) => void (listeners.get(type) ?? listeners.set(type, new Set()).get(type))!.add(listener),
    removeEventListener: (type: string, listener: Listener) => void listeners.get(type)?.delete(listener),
    emit: (type: string, event: { persisted?: boolean } = {}) => listeners.get(type)?.forEach((listener) => listener(event)),
    count: () => [...listeners.values()].reduce((sum, set) => sum + set.size, 0),
  };
}

/** A BroadcastChannel stand-in that remembers every instance the host opened. */
class FakeChannel {
  static opened: FakeChannel[] = [];
  readonly posted: unknown[] = [];
  closed = false;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  constructor(readonly name: string) {
    FakeChannel.opened.push(this);
  }
  postMessage(message: unknown): void {
    this.posted.push(message);
  }
  close(): void {
    this.closed = true;
  }
}

const memory = () => {
  const items = new Map<string, string>();
  return {
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => void items.set(key, value),
    removeItem: (key: string) => void items.delete(key),
  };
};

/** Loads a fresh copy of the browser entry in a scope that holds `globals`, and answers the host a session gets there. */
async function hostIn(globals: Record<string, unknown>): Promise<SdkHost> {
  for (const [name, value] of Object.entries(globals)) vi.stubGlobal(name, value);
  vi.resetModules();
  await import("../src/browser.js");
  const { hostOf } = await import("../src/session.js");
  const { JsSpanSink } = await import("../src/spans.js");
  return hostOf({ credential: "anonymous" }, new JsSpanSink());
}

afterEach(() => {
  vi.unstubAllGlobals();
  FakeChannel.opened = [];
});

describe("browser entry defaults", () => {
  it("supplies nothing outside a page and a worker", async () => {
    const host = await hostIn({});
    expect([host.durableStore, host.tabStore, host.channel, host.onResume]).toEqual([null, null, null, null]);
  });

  it("is not a Window when the document has no event target to listen on", async () => {
    const host = await hostIn({ document: {}, localStorage: memory(), BroadcastChannel: FakeChannel });
    expect([host.durableStore, host.tabStore, host.channel, host.onResume]).toEqual([null, null, null, null]);
  });

  it("supplies the page's stores, a channel and the resume signal in a Window", async () => {
    const local = memory();
    const session = memory();
    const page = target();
    const host = await hostIn({ document: page, addEventListener: page.addEventListener, removeEventListener: page.removeEventListener, localStorage: local, sessionStorage: session, BroadcastChannel: FakeChannel });
    expect(host.durableStore).toBe(local);
    expect(host.tabStore).toBe(session);
    expect(host.channel).toBeTypeOf("function");
    expect(host.onResume).toBeTypeOf("function");
  });

  it("holds no store that the page names but the browser blocks", async () => {
    const page = target();
    const names = ["localStorage", "sessionStorage"] as const;
    const originals = names.map((name) => Object.getOwnPropertyDescriptor(globalThis, name));
    for (const name of names) {
      Object.defineProperty(globalThis, name, {
        configurable: true,
        get: () => {
          throw new Error("SecurityError");
        },
      });
    }
    try {
      const host = await hostIn({ document: page, addEventListener: page.addEventListener, removeEventListener: page.removeEventListener });
      expect(host.durableStore).toBeNull();
      expect(host.tabStore).toBeNull();
    } finally {
      names.forEach((name, index) => {
        const original = originals[index];
        if (original === undefined) delete (globalThis as Record<string, unknown>)[name];
        else Object.defineProperty(globalThis, name, original);
      });
    }
  });

  it("supplies only the channel in a Worker", async () => {
    const host = await hostIn({ WorkerGlobalScope: class {}, localStorage: memory(), BroadcastChannel: FakeChannel });
    expect([host.durableStore, host.tabStore, host.onResume]).toEqual([null, null, null]);
    expect(host.channel).toBeTypeOf("function");
  });

  it("refuses to open a channel where the browser has no BroadcastChannel", async () => {
    const host = await hostIn({ WorkerGlobalScope: class {}, BroadcastChannel: undefined });
    expect(() => host.channel?.("x")).toThrow("no BroadcastChannel");
  });

  it("moves the page of a Window with location.assign and has no navigation in a Worker", async () => {
    const assigned: string[] = [];
    const page = target();
    const windowed = await hostIn({ document: page, addEventListener: page.addEventListener, removeEventListener: page.removeEventListener, location: { assign: (href: string) => void assigned.push(href) } });
    windowed.navigate?.("/login");
    expect(assigned).toEqual(["/login"]);
    vi.unstubAllGlobals();
    const worker = await hostIn({ WorkerGlobalScope: class {} });
    expect(worker.navigate).toBeNull();
  });

  it("lets a session's own host I/O replace the defaults", async () => {
    const own = memory();
    const page = target();
    await hostIn({ document: page, addEventListener: page.addEventListener, removeEventListener: page.removeEventListener, localStorage: memory() });
    const { hostOf } = await import("../src/session.js");
    const { JsSpanSink } = await import("../src/spans.js");
    const host = hostOf({ credential: "anonymous", hostIo: { durableStore: own, onResume: null } }, new JsSpanSink());
    expect(host.durableStore).toBe(own);
    expect(host.onResume).toBeNull();
  });
});

describe("browser channel", () => {
  const open = async (name: string): Promise<{ channel: SdkChannel; inner: FakeChannel }> => {
    const host = await hostIn({ WorkerGlobalScope: class {}, BroadcastChannel: FakeChannel });
    const channel = host.channel!(name);
    return { channel, inner: FakeChannel.opened[0]! };
  };

  it("opens the channel the core names and forwards posts and close", async () => {
    const { channel, inner } = await open("the-core-chose-this");
    const bytes = new Uint8Array([1, 2, 3]);
    channel.postMessage(bytes);
    channel.close();
    expect(inner.name).toBe("the-core-chose-this");
    expect(inner.posted).toEqual([bytes]);
    expect(inner.closed).toBe(true);
  });

  it("delivers received bytes to the core and nothing else", async () => {
    const { channel, inner } = await open("c");
    const received: Uint8Array[] = [];
    channel.onmessage = (message) => received.push(message);
    inner.onmessage?.({ data: new Uint8Array([9]) });
    inner.onmessage?.({ data: "text" });
    inner.onmessage?.({ data: { not: "bytes" } });
    expect(received).toEqual([new Uint8Array([9])]);
  });

  it("drops a message that arrives while the core has no handler", async () => {
    const { channel, inner } = await open("c");
    expect(channel.onmessage).toBeNull();
    expect(() => inner.onmessage?.({ data: new Uint8Array([1]) })).not.toThrow();
  });
});

describe("browser resume signal", () => {
  const pageHost = async () => {
    const doc = Object.assign(target(), { visibilityState: "visible" });
    const win = target();
    const host = await hostIn({ document: doc, addEventListener: win.addEventListener, removeEventListener: win.removeEventListener });
    return { doc, win, subscribe: host.onResume! };
  };

  it("fires when the page becomes visible and not when it becomes hidden", async () => {
    const { doc, subscribe } = await pageHost();
    const listener = vi.fn();
    subscribe(listener);
    doc.visibilityState = "hidden";
    doc.emit("visibilitychange");
    expect(listener).not.toHaveBeenCalled();
    doc.visibilityState = "visible";
    doc.emit("visibilitychange");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("fires on the document's resume", async () => {
    const { doc, subscribe } = await pageHost();
    const listener = vi.fn();
    subscribe(listener);
    doc.emit("resume");
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("fires on pageshow only when the page came back from the back-forward cache", async () => {
    const { win, subscribe } = await pageHost();
    const listener = vi.fn();
    subscribe(listener);
    win.emit("pageshow", { persisted: false });
    win.emit("pageshow", {});
    expect(listener).not.toHaveBeenCalled();
    win.emit("pageshow", { persisted: true });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("stops listening once unsubscribed", async () => {
    const { doc, win, subscribe } = await pageHost();
    const listener = vi.fn();
    const unsubscribe = subscribe(listener);
    expect(doc.count() + win.count()).toBe(3);
    unsubscribe();
    expect(doc.count() + win.count()).toBe(0);
    doc.emit("resume");
    win.emit("pageshow", { persisted: true });
    expect(listener).not.toHaveBeenCalled();
  });

  it("subscribes and unsubscribes on a document that cannot dispatch", async () => {
    const win = target();
    const host = await hostIn({ document: {}, addEventListener: win.addEventListener, removeEventListener: win.removeEventListener });
    const unsubscribe = host.onResume!(() => undefined);
    expect(win.count()).toBe(1);
    unsubscribe();
    expect(win.count()).toBe(0);
  });
});

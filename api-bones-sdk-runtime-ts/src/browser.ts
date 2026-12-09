// SPDX-License-Identifier: MIT
// The browser entry of the package: the runtime, and the raw I/O a Window or Worker provides to the core.
// Every policy (keys, partition, channel names, credentials, signals) is the core's; this file only hands over
// the browser's own stores, channel and resume events.
import { installHostIoDefaults, refuseNonBrowserMembers, type KeyValueStore, type SdkChannel, type SdkHostIo } from "./session.js";

export * from "./index.js";

type Scope = typeof globalThis & {
  document?: { visibilityState?: string; addEventListener?: (type: string, listener: () => void) => void; removeEventListener?: (type: string, listener: () => void) => void };
  addEventListener?: (type: string, listener: (event: { persisted?: boolean }) => void) => void;
  removeEventListener?: (type: string, listener: (event: { persisted?: boolean }) => void) => void;
  BroadcastChannel?: new (name: string) => {
    postMessage(message: unknown): void;
    onmessage: ((event: { data: unknown }) => void) | null;
    close(): void;
  };
  WorkerGlobalScope?: unknown;
};

const scope = globalThis as Scope;
const inWindow = typeof scope.document !== "undefined" && typeof scope.addEventListener === "function";
const inWorker = !inWindow && typeof scope.WorkerGlobalScope !== "undefined";

/** The Web Storage the page names, or none when reading it throws (an opaque origin, a blocked store). */
function webStorage(name: "localStorage" | "sessionStorage"): KeyValueStore | null {
  if (!inWindow) return null;
  try {
    return (scope as unknown as Record<string, KeyValueStore | undefined>)[name] ?? null;
  } catch {
    return null;
  }
}

function channelOf(name: string): SdkChannel {
  const Channel = scope.BroadcastChannel;
  if (Channel === undefined) throw new Error("no BroadcastChannel");
  const inner = new Channel(name);
  const channel: SdkChannel = {
    postMessage: (message) => inner.postMessage(message),
    onmessage: null,
    close: () => inner.close(),
  };
  inner.onmessage = (event) => {
    if (event.data instanceof Uint8Array) channel.onmessage?.(event.data);
  };
  return channel;
}

function onResume(listener: () => void): () => void {
  const doc = scope.document;
  const visible = (): void => {
    if (doc?.visibilityState === "visible") listener();
  };
  const shown = (event: { persisted?: boolean }): void => {
    if (event.persisted === true) listener();
  };
  // Page Lifecycle dispatches `resume` at the document; `pageshow` at the window.
  doc?.addEventListener?.("visibilitychange", visible);
  doc?.addEventListener?.("resume", listener);
  scope.addEventListener?.("pageshow", shown);
  return () => {
    doc?.removeEventListener?.("visibilitychange", visible);
    doc?.removeEventListener?.("resume", listener);
    scope.removeEventListener?.("pageshow", shown);
  };
}

const defaults: SdkHostIo = {
  durableStore: webStorage("localStorage"),
  tabStore: webStorage("sessionStorage"),
  channel: inWindow || inWorker ? channelOf : null,
  onResume: inWindow ? onResume : null,
  navigate: inWindow ? (href) => (scope as unknown as { location: { assign(href: string): void } }).location.assign(href) : null,
};

installHostIoDefaults(defaults);
refuseNonBrowserMembers();

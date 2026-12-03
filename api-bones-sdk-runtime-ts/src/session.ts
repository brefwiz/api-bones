// SPDX-License-Identifier: MIT
import { create, toBinary } from "@bufbuild/protobuf";
import { CredentialAnswerSchema, CredentialSchema, type Credential as CredentialMessage } from "./generated/bones/sdk/v1/boundary_pb.js";
import { BonesError } from "./errors.js";
import type { JsSpanSink } from "./spans.js";

/** The boundary version this runtime speaks; a core built for another version refuses to construct a client. */
export const RUNTIME_BOUNDARY = 1;

/** What the host reads about the caller before every send. */
export interface Credential {
  readonly subject: string;
  readonly org: string;
  readonly headers: Readonly<Record<string, string>>;
}

/** What the core asks of the host's credential. */
export interface CredentialAsk {
  /** True when the server refused the credential last answered: answer a renewed one if there is one. */
  readonly refresh: boolean;
  /** Aborted when the call that waits for the answer ended before it arrived. */
  readonly signal: AbortSignal;
}

/** How a client authenticates: explicitly anonymous, or a credential answered whenever the core asks for it. */
export type CredentialSource = "anonymous" | ((ask: CredentialAsk) => Promise<Credential>);

/** A synchronous key/value store the host owns; the core decides every key and value. */
export interface KeyValueStore {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** A broadcast channel of raw message bytes; the core decides the name and the messages. */
export interface SdkChannel {
  postMessage(message: Uint8Array): void;
  onmessage: ((message: Uint8Array) => void) | null;
  close(): void;
}

/**
 * The host I/O the core reaches through the call environment. An omitted member
 * takes the default of the entry the runtime was loaded through (the browser
 * entry supplies one in a Window or Worker); `null` removes the capability.
 */
export interface SdkHostIo {
  /** Default in a Window: `localStorage`. */
  readonly durableStore?: KeyValueStore | null;
  /** Default in a Window: `sessionStorage`. */
  readonly tabStore?: KeyValueStore | null;
  /** Default in a Window or Worker: `BroadcastChannel`. */
  readonly channel?: ((name: string) => SdkChannel) | null;
  /** Default in a Window: `visibilitychange` to visible, `resume` and `pageshow`. Returns the unsubscribe. */
  readonly onResume?: ((listener: () => void) => () => void) | null;
}

/** The raw I/O an entry of the runtime supplies where the session names none. */
export type SdkHostIoDefaults = SdkHostIo;

let hostIoDefaults: SdkHostIoDefaults = {};

/** Installs the defaults of this entry. Only an entry that runs in a browser calls it. */
export function installHostIoDefaults(defaults: SdkHostIoDefaults): void {
  hostIoDefaults = defaults;
}

/** The caller's session: what every client of an SDK opened from it authenticates with. */
export interface SdkSession {
  /**
   * Reject, or answer no credential, once the session has ended (sign-out); the core then drops every page it held for this session.
   */
  readonly credential: CredentialSource;
  /** Called when a server refused the credential as unauthenticated and a renewed one did not cure it. */
  readonly onUnauthenticated?: () => void;
  /** The host I/O of the core: stores, channel and resume signal. Omitted members take the entry's defaults. */
  readonly hostIo?: SdkHostIo;
}

/** The object the Rust core calls back into: the credential, the unauthenticated notice and the span sink. */
export interface SdkHost {
  readonly anonymous: boolean;
  /** Absent for an anonymous host. Answers the bytes of a `bones.sdk.v1.CredentialAnswer`. */
  readonly credential?: (refresh: boolean, signal: AbortSignal) => Promise<Uint8Array>;
  readonly unauthenticated: () => void;
  readonly start: (bytes: Uint8Array) => Uint8Array;
  readonly end: (bytes: Uint8Array) => void;
  /** Raw I/O for the core; absent when the host has none. */
  readonly durableStore: KeyValueStore | null;
  readonly tabStore: KeyValueStore | null;
  readonly channel: ((name: string) => SdkChannel) | null;
  readonly onResume: ((listener: () => void) => () => void) | null;
}

/** The raw I/O of `session`: a member it names, else the default of the entry, else none. */
function ioOf(session: SdkSession): Pick<SdkHost, "durableStore" | "tabStore" | "channel" | "onResume"> {
  const own = session.hostIo ?? {};
  return {
    durableStore: own.durableStore === undefined ? (hostIoDefaults.durableStore ?? null) : own.durableStore,
    tabStore: own.tabStore === undefined ? (hostIoDefaults.tabStore ?? null) : own.tabStore,
    channel: own.channel === undefined ? (hostIoDefaults.channel ?? null) : own.channel,
    onResume: own.onResume === undefined ? (hostIoDefaults.onResume ?? null) : own.onResume,
  };
}

function message(credential: Credential): CredentialMessage {
  return create(CredentialSchema, { subject: credential.subject, org: credential.org, headers: { ...credential.headers } });
}

/**
 * The host object of one client built from `session`. It answers the core's
 * credential asks as `bones.sdk.v1.CredentialAnswer` bytes: the credential the
 * session answers, in full, every time. The host keeps no state between asks,
 * so one session may back any number of clients and an ask the core abandons
 * leaves nothing behind. Whether a refresh renewed anything is the core's to
 * decide, by comparing what it sent with what the refresh answered. Spans go
 * to `sink`.
 */
export function hostOf(session: SdkSession, sink: JsSpanSink): SdkHost {
  const source = session.credential;
  const common = {
    unauthenticated: (): void => session.onUnauthenticated?.(),
    start: (bytes: Uint8Array): Uint8Array => sink.start(bytes),
    end: (bytes: Uint8Array): void => sink.end(bytes),
    ...ioOf(session),
  };
  if (typeof source !== "function") return { anonymous: true, ...common };
  return {
    anonymous: false,
    credential: async (refresh, signal) =>
      toBinary(
        CredentialAnswerSchema,
        create(CredentialAnswerSchema, { answer: { case: "credential", value: message(await source({ refresh, signal })) } }),
      ),
    ...common,
  };
}

/** The origin of the page the code runs in, where a client's base address defaults to. */
export function pageOrigin(): string {
  const origin = (globalThis as { location?: { origin?: string } }).location?.origin;
  if (origin === undefined || origin === "" || origin === "null") {
    throw new BonesError({
      code: "VALIDATION_FAILED",
      emitter: "bones",
      platform: "VALIDATION_FAILED",
      connectCode: "invalid_argument",
      message: "no page origin; pass baseUrl",
    });
  }
  return origin;
}

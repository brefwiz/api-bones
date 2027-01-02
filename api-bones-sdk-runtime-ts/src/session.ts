// SPDX-License-Identifier: MIT
import { create, toBinary, type MessageInitShape } from "@bufbuild/protobuf";
import { context } from "@opentelemetry/api";
import { CredentialAnswerSchema, CredentialSchema, type Credential as CredentialMessage } from "./generated/bones/sdk/v1/boundary_pb.js";
import { callErrorOf } from "./call-error.js";
import { BonesError } from "./errors.js";
import type { JsSpanSink } from "./spans.js";

/** The boundary version this runtime speaks; a core built for another version refuses to construct a client. */
export const RUNTIME_BOUNDARY = 3;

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

/** The member of a credential object of an SDK, which only its generated class declares. Registered, so two copies of the runtime agree on it. */
export const credentialAnswer: unique symbol = Symbol.for("@brefwiz/api-bones-sdk/credential-answer");

/** The member through which a credential object answers the peers it may be sent to, as bytes the core decodes. */
export const credentialPeers: unique symbol = Symbol.for("@brefwiz/api-bones-sdk/credential-peers");

/** An object of an SDK whose Rust core answers credential asks: the bytes of a `bones.sdk.v1.CredentialAnswer`, renewed first when `refresh` is true. */
export interface CredentialObject {
  [credentialAnswer](refresh: boolean, signal: AbortSignal): Promise<Uint8Array>;
  /** The bytes naming the peers; absent on an object that names none. */
  [credentialPeers]?(): Uint8Array;
}

/** The member a {@link sourceRefusal} holds its error under. Registered, so two copies of the runtime agree on it. */
const sourceRefused: unique symbol = Symbol.for("@brefwiz/api-bones-sdk/source-refusal");

/**
 * What a credential function throws to have its caller read `error`. The call
 * ends with it: nothing is sent, retried or renewed, and `onUnauthenticated` is
 * not called. Anything else the function throws is answered with a fixed
 * refusal, so none of its text reaches the caller. `error` is not changed.
 */
export function sourceRefusal(error: BonesError): Error {
  return Object.assign(new Error("the credential source refused the call"), { [sourceRefused]: error });
}

/** The error `thrown` holds when {@link sourceRefusal} made it. */
function refusalIn(thrown: unknown): BonesError | undefined {
  return typeof thrown === "object" && thrown !== null ? (thrown as { readonly [sourceRefused]?: BonesError })[sourceRefused] : undefined;
}

/** How a client authenticates: explicitly anonymous, a credential answered whenever the core asks for it, or a credential object of an SDK. */
export type CredentialSource = "anonymous" | ((ask: CredentialAsk) => Promise<Credential>) | CredentialObject;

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
  /** Default in a Window: `location.assign`. */
  readonly navigate?: ((href: string) => void) | null;
}

/** The bytes of a session's cookie jar, as the core reads and writes them. Both members are synchronous. */
export interface SdkJarStore {
  load(): Uint8Array;
  store(bytes: Uint8Array): void;
}

/**
 * The cookies of a browser session held by a host that is not a browser, made
 * by `cookieJar` of the Node entry. Every client of a session that names it
 * calls as that one session, at the page origin of its base address.
 */
export interface SdkCookieJar {
  /** What the core keeps the session in. Its bytes are credentials. */
  readonly store: SdkJarStore;
  /** The page origin of the session; undefined until it was named or a client bound it. */
  readonly origin: string | undefined;
  /** The cookies held, with their values, which are credentials: what a test's browser loads to act as this session. */
  cookies(): ReadonlyArray<{ readonly name: string; readonly value: string }>;
}

/**
 * A certificate a host that is not a browser calls with. The core reads it,
 * refuses what is unusable and presents it only to a server `trustPem` vouches
 * for, in place of any other identity. A new certificate is a new session.
 */
export interface SdkClientIdentity {
  /** The PEM certificates of the caller, leaf first. */
  readonly chainPem: string;
  /** The PEM private key of the leaf. It is a credential. */
  readonly keyPem: string;
  /** The closed PEM CA set the server's certificate is verified against. */
  readonly trustPem: string;
  /** The SPIFFE IDs one of which the server must present; absent or empty, the server's name is verified. */
  readonly peerSpiffeIds?: readonly string[];
}

/**
 * The one server a host holding no certificate calls under Node, with the
 * `authorization` of its credential: the server's chain leads to `trustPem`.
 * With `serverSpiffeId`, its leaf carries exactly that ID, signed by a root of
 * `trustPem` directly or through intermediates that may vouch for it; the URL
 * host names nothing. With none, its
 * leaf names the URL host and no intermediate of the path names a SPIFFE ID. Only `https` to a workload of the fleet is reached. The path is verified with
 * Ed25519 and ECDSA P-256 with SHA-256 certificate signatures only. A new
 * anchor is a new session.
 */
export interface SdkServerTrust {
  /** The closed PEM CA set the server's certificate is verified against. */
  readonly trustPem: string;
  /** The SPIFFE ID of the server; with no such member, the server's name is verified. An empty ID and a member holding `undefined` are refused. */
  readonly serverSpiffeId?: string;
}

let entryJar: (() => SdkCookieJar) | undefined;
let entryIsBrowser = false;

/** Installs the jar a {@link browserBffSession} of this entry holds. Only an entry that runs outside a browser calls it. */
export function installEntryCookieJar(jar: () => SdkCookieJar): void {
  entryJar = jar;
}

/** Makes {@link hostOf} refuse a session naming a cookie jar, a client identity or a server trust. Only the browser entry calls it: a browser keeps its own cookies and certificates and verifies its own servers. */
export function refuseNonBrowserMembers(): void {
  entryIsBrowser = true;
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
   * A rejection the caller should read is thrown with {@link sourceRefusal}.
   */
  readonly credential: CredentialSource;
  /** Called when a server refused the credential as unauthenticated and a renewed one did not cure it. */
  readonly onUnauthenticated?: () => void;
  /** The host I/O of the core: stores, channel, resume signal and navigation. Omitted members take the entry's defaults. */
  readonly hostIo?: SdkHostIo;
  /** The browser session this host calls as, outside a browser. A client refuses a base address that is not at the jar's page origin. */
  readonly cookieJar?: SdkCookieJar;
  /** The certificate this host calls with, outside a browser. A client refuses a base address that is not `https`. */
  readonly clientIdentity?: SdkClientIdentity;
  /** The server this host calls with no certificate, outside a browser. Refused beside `clientIdentity` or `cookieJar`. A credential that names its peers opens, and every call of it is refused `failed_precondition` before it is sent. */
  readonly serverTrust?: SdkServerTrust;
  /**
   * The language tag the viewer wants answers in, asked once per call. Every client opened over this session sends it as
   * `accept-language`; no answer, or text that is not a language tag, sends none.
   */
  readonly locale?: () => string | null | undefined;
}

/** What a backend-for-frontend session takes besides its cookies. */
export type BrowserBffSessionOptions = Pick<SdkSession, "onUnauthenticated" | "hostIo" | "locale">;

/**
 * The session of a product served by its backend-for-frontend: no credential is
 * presented, the session cookie authenticates. In a browser the browser keeps
 * it and sends it; under Node each call of this holds a fresh cookie jar.
 */
export function browserBffSession(options: BrowserBffSessionOptions = {}): SdkSession {
  const jar = entryJar?.();
  return { ...options, credential: "anonymous", ...(jar === undefined ? {} : { cookieJar: jar }) };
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
  readonly navigate: ((href: string) => void) | null;
  /** The bytes of the session's cookie jar; `null` when it names none. */
  readonly cookieJar: SdkJarStore | null;
  /** The certificate the session calls with, or the server trust it calls under with none; `null` when it names neither. */
  readonly clientIdentity: SdkClientIdentity | SdkServerTrust | null;
  /** The session's locale source; `null` when it names none. */
  readonly locale: (() => string | null | undefined) | null;
  /** The version of the SDK package the client is of; absent when it states none. */
  readonly sdkVersion?: string;
  /** The entry of the runtime the client runs in. */
  readonly sdkRuntime: "browser" | "node";
}

/** The raw I/O of `session`: a member it names, else the default of the entry, else none. */
function ioOf(session: SdkSession): Pick<SdkHost, "durableStore" | "tabStore" | "channel" | "onResume" | "navigate"> {
  const own = session.hostIo ?? {};
  return {
    durableStore: own.durableStore === undefined ? (hostIoDefaults.durableStore ?? null) : own.durableStore,
    tabStore: own.tabStore === undefined ? (hostIoDefaults.tabStore ?? null) : own.tabStore,
    channel: own.channel === undefined ? (hostIoDefaults.channel ?? null) : own.channel,
    onResume: own.onResume === undefined ? (hostIoDefaults.onResume ?? null) : own.onResume,
    navigate: own.navigate === undefined ? (hostIoDefaults.navigate ?? null) : own.navigate,
  };
}

function message(credential: Credential): CredentialMessage {
  return create(CredentialSchema, { subject: credential.subject, org: credential.org, headers: { ...credential.headers } });
}

function refused(why: string): BonesError {
  return new BonesError({ code: "VALIDATION_FAILED", emitter: "bones", platform: "VALIDATION_FAILED", connectCode: "invalid_argument", message: why });
}

/**
 * The member a server trust travels in, its ID stated from the trust itself: a
 * spread drops one that is inherited or a getter of its class. A member that is
 * there and holds no ID is refused, not taken for a trust that names none.
 */
function trustMember(trust: SdkServerTrust): SdkServerTrust {
  const serverSpiffeId = trust?.serverSpiffeId;
  if (serverSpiffeId === undefined && trust !== null && "serverSpiffeId" in trust)
    throw refused("a server trust stating `serverSpiffeId` states an ID: leave the member out to name none");
  return { ...trust, serverSpiffeId };
}

/**
 * The host object of one client built from `session`. It answers the core's
 * credential asks as `bones.sdk.v1.CredentialAnswer` bytes: the credential the
 * session answers, in full, every time. The host keeps no state between asks,
 * so one session may back any number of clients and an ask the core abandons
 * leaves nothing behind. Whether a refresh renewed anything is the core's to
 * decide, by comparing what it sent with what the refresh answered. Spans go
 * to `sink`. `sdkVersion` is the version of the SDK package the client is of,
 * which its calls report.
 */
export function hostOf(session: SdkSession, sink: JsSpanSink, sdkVersion?: string): SdkHost {
  const source = session.credential;
  if (entryIsBrowser && session.cookieJar !== undefined) throw refused("a browser keeps its own cookies: a cookie jar is for a host that is not one");
  if (entryIsBrowser && session.clientIdentity !== undefined) throw refused("a browser presents its own certificates: a client identity is for a host that is not one");
  if (entryIsBrowser && session.serverTrust !== undefined) throw refused("a browser verifies its own servers: a server trust is for a host that is not one");
  if (session.serverTrust !== undefined && (session.clientIdentity !== undefined || session.cookieJar !== undefined))
    throw refused("a server trust calls with no certificate and no cookie: it is stated without a client identity and without a cookie jar");
  const common = {
    unauthenticated: (): void => session.onUnauthenticated?.(),
    // The core polls its futures in whatever async context scheduled its queue,
    // so a span starts in the context this host was made in.
    start: context.bind(context.active(), (bytes: Uint8Array): Uint8Array => sink.start(bytes)),
    end: (bytes: Uint8Array): void => sink.end(bytes),
    ...ioOf(session),
    cookieJar: session.cookieJar?.store ?? null,
    // A server trust travels in the identity's member: a core that does not
    // know it refuses the member instead of calling without it. The core tells
    // one by its own `serverSpiffeId`, so a trust naming no ID states it too.
    clientIdentity: session.serverTrust === undefined ? (session.clientIdentity ?? null) : trustMember(session.serverTrust),
    locale: session.locale?.bind(session) ?? null,
    ...(sdkVersion === undefined ? {} : { sdkVersion }),
    sdkRuntime: entryIsBrowser ? ("browser" as const) : ("node" as const),
  };
  if (typeof source === "object" && source !== null && typeof source[credentialAnswer] === "function") {
    // The core reads the peers through the host; the bytes pass through unread.
    const peers = typeof source[credentialPeers] === "function" ? { credentialPeers: source[credentialPeers].bind(source) } : {};
    return { anonymous: false, credential: (refresh, signal) => source[credentialAnswer](refresh, signal), ...peers, ...common };
  }
  if (typeof source !== "function") return { anonymous: true, ...common };
  return {
    anonymous: false,
    credential: async (refresh, signal) => {
      let answer: MessageInitShape<typeof CredentialAnswerSchema>["answer"];
      try {
        answer = { case: "credential", value: message(await source({ refresh, signal })) };
      } catch (thrown) {
        const refusal = refusalIn(thrown);
        if (refusal === undefined) throw thrown;
        answer = { case: "refusal", value: callErrorOf(refusal) };
      }
      return toBinary(CredentialAnswerSchema, create(CredentialAnswerSchema, { answer }));
    },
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

// SPDX-License-Identifier: MIT
import { constants as cryptoConstants, createHash } from "node:crypto";
// The default import reads `lookup` off the module at each call, so a resolver replaced on it applies here.
import dns from "node:dns";
import { readFile, stat } from "node:fs/promises";
import * as http2 from "node:http2";
import * as net from "node:net";
import { Duplex } from "node:stream";
import * as tls from "node:tls";

// The host half of the Node transport of the wasm core: a byte pipe over
// `node:http2` that the core drives. The core decides every policy (which
// identity, which peer, which trust, when a generation changes); this module
// holds sockets and nothing else.

/** The slot the exchange is installed in; the core reads it on every call. */
export const EXCHANGE_SLOT = Symbol.for("brefwiz.api-bones.node-exchange");

/** PEM text the core supplies for one TLS connection. `cert` and `key` are null together. */
export interface TlsMaterial {
  /** The only trust of the connection; null means Node's default roots. */
  readonly ca: string | null;
  /** The chain presented to the peer, leaf first. */
  readonly cert: string | null;
  /** The private key of `cert` (PKCS8). */
  readonly key: string | null;
}

/** Where a request goes: a TCP endpoint (TLS when `tls` is set, else h2c) or a unix socket. */
export type ExchangeConnect =
  | {
      readonly tcp: {
        readonly host: string;
        readonly port: number;
        /** The SNI name; not sent when `host` is an IP literal. */
        readonly servername: string;
        readonly tls: TlsMaterial | null;
      };
    }
  | { readonly unix: string };

/**
 * The socket facts the exchange states of one attempt: on a rejection and on a
 * failed body stream's error as `wire`, and to `recordWire`. A member that is
 * not known is left out; `remoteAddress` and `remotePort` come together.
 */
export interface ExchangeWire {
  /** A `WireStage` name. */
  readonly stage: string;
  /** An IP literal without brackets. */
  readonly remoteAddress?: string;
  readonly remotePort?: number;
  readonly tlsVersion?: "TLSv1.2" | "TLSv1.3";
  readonly alpn?: string;
  /** The connection's cumulative total, once TCP connected. */
  readonly bytesWritten?: number;
  readonly bytesRead?: number;
  /** The RST_STREAM or GOAWAY error code. */
  readonly h2Code?: number;
  /** The stream closed with an error code that neither a GOAWAY nor this client's own close put there. */
  readonly streamReset?: true;
}

/** One request the core hands to the exchange. */
export interface ExchangeRequest {
  readonly connect: ExchangeConnect;
  /** Names the wasm module that built the request; generations are only compared within one owner. */
  readonly owner: string;
  /** 0 is a connection with no identity; every other value is the identity generation the request was minted under. */
  readonly generation: number;
  readonly method: string;
  /** Path and query. */
  readonly path: string;
  /** Lower-case names, no pseudo-headers. */
  readonly headers: ReadonlyArray<readonly [string, string]>;
  /** The names in `headers` the core marked sensitive: HPACK never indexes their values. */
  readonly sensitive?: readonly string[];
  readonly body: Uint8Array;
  readonly signal: AbortSignal;
  /**
   * Present for an in-fleet call: takes the verified peer chain (DER, leaf first)
   * and answers the reason the peer is refused, or undefined to admit it.
   */
  readonly peerAdmissible: ((chain: Uint8Array[]) => string | undefined) | null;
  /**
   * Present for an anchored call: takes the textual address a connection is made to and answers the
   * reason it is refused, or undefined to admit it. The exchange resolves the host itself, refuses
   * when any resolved address is refused, and fails the call with `code: "PEER_DESTINATION_REFUSED"`
   * before it connects. Such a call has a connect-time chain check only through `peerAdmissible`.
   */
  readonly destinationAdmissible: ((address: string) => string | undefined) | null;
  /**
   * Present for a call that wants the facts of an attempt the core abandons. The exchange calls it
   * synchronously before it tears the stream down: from the `signal`'s abort listener, and from the
   * body stream's `cancel()`. It is not called once the exchange ended.
   */
  readonly recordWire: ((wire: ExchangeWire) => void) | null;
  /**
   * Present for a pinned call: the SPIFFE IDs, sorted, one of which the peer must present. A session
   * serves only requests that state the same set.
   */
  readonly peers: readonly string[] | null;
  /**
   * A call nobody waits for: it never holds its session open for the process. A session it shares
   * with another call is still held while that call holds it.
   */
  readonly background: boolean;
}

/** What the exchange answers: the head, and the body bytes as the server sent them. */
export interface ExchangeResponse {
  readonly status: number;
  /** Lower-case names, no pseudo-headers. */
  readonly headers: Array<[string, string]>;
  readonly body: ReadableStream<Uint8Array>;
  /** The trailers, as `headers` states headers; empty until `body` has ended. */
  trailers(): Array<[string, string]>;
}

/** A connection {@link Exchange.sqlConnect} opened, opaque to the core. */
export type SqlConnection = Readonly<{ label: string }>;

export interface SqlConnectOptions {
  readonly applicationName: string | null;
  readonly connectTimeoutMs: number | null;
  /** Names the connection in the line a lost connection writes to stderr. */
  readonly label: string;
}

/** Every cell is the Postgres text form of its value, or `null`. */
export interface SqlRows {
  readonly columns: string[];
  readonly rows: Array<Array<string | null>>;
  readonly affected: number | null;
}

/** The function installed in {@link EXCHANGE_SLOT}. */
export interface Exchange {
  (request: ExchangeRequest): Promise<ExchangeResponse>;
  /** The core asks for no more calls of `owner`: calls in flight finish, then its connections close. */
  release(owner: string): void;
  /** States that a session is kept per `peers` set; the core refuses a pinned call without it. */
  readonly keysPeers: true;
  /** The text of the file at `path`, or `null` when it is missing or unreadable. */
  readText(path: string): Promise<string | null>;
  /** The value of the environment variable `name`, or `null` when it is unset. */
  readEnv(name: string): string | null;
  /** Whether `path` is a unix socket; false when it cannot be told. */
  isSocket(path: string): Promise<boolean>;
  /**
   * Writes `line` to the unix socket at `path` over a connection of its own and
   * answers the text up to the first newline. `signal` ends the call and closes
   * the connection; how long to wait is the core's to say. Rejects with an error
   * whose `code` is `CONNECT`, `IO`, `TOO_LONG`, `CLOSED` or `ABORTED`.
   */
  unixLine(path: string, line: Uint8Array, maxLine: number, signal: AbortSignal): Promise<string>;
  /**
   * Opens a Postgres connection through the optional `pg` peer. Rejects with an
   * error whose `code` is the SQLSTATE of a server refusal, `UNAVAILABLE` when
   * `pg` cannot be loaded, or `CONNECT`.
   */
  sqlConnect(url: string, options: SqlConnectOptions): Promise<SqlConnection>;
  /**
   * Runs one statement on the connection. `signal` ends the call and closes the
   * connection. Rejects with an error whose `code` is the SQLSTATE of a server
   * refusal, `CLOSED`, `ABORTED` or `IO`.
   */
  sqlQuery(connection: SqlConnection, sql: string, params: ReadonlyArray<string | null>, signal: AbortSignal): Promise<SqlRows>;
  /** Ends the connection and answers the message of its first loss, or `null`. */
  sqlEnd(connection: SqlConnection): Promise<string | null>;
}

/** An exchange with its own session pool. */
export interface NodeExchange {
  readonly exchange: Exchange;
  /** Destroys every pooled session. */
  close(): void;
}

// AEAD suites only, at least security level 2. TLS 1.3 suites are all AEAD.
const CIPHERS = "ECDHE+AESGCM:ECDHE+CHACHA20:@SECLEVEL=2";

interface Entry {
  readonly generation: number;
  readonly session: http2.ClientHttp2Session;
  /** Settles when the connection (including its TLS handshake) is usable. */
  readonly ready: Promise<void>;
  /** What its socket states; null for the unix socket, which states nothing. */
  readonly socket: SocketState | null;
  /** Calls that hold the session open for the process: connecting, or a stream read from. */
  active: number;
  /** Calls that picked the connection and still wait for their answer's head. */
  waiting: number;
  /** No further call picks it. */
  retired: boolean;
}

/**
 * Closes a retired connection once no call waits for its answer's head on it; open streams finish.
 * A close sends GOAWAY ahead of a request still queued, which the peer then refuses.
 */
function drain(entry: Entry): void {
  if (entry.retired && entry.waiting === 0) entry.session.close();
}

/** Takes `entry` out of service without failing a call that already picked it. */
function retire(entry: Entry): void {
  entry.retired = true;
  drain(entry);
}

interface Group {
  readonly owner: string;
  /** The newest generation seen on this (owner, connect, peers). */
  newest: number;
  readonly entries: Map<string, Entry>;
}

function abortError(): DOMException {
  return new DOMException("the call was aborted", "AbortError");
}

/** How far a connection got, and what it learned on the way. */
interface SocketState {
  phase: "dns" | "tcp_connect" | "tls_handshake" | "connected";
  remote?: { readonly remoteAddress: string; readonly remotePort: number };
  tlsVersion?: "TLSv1.2" | "TLSv1.3";
  alpn?: string;
  /** The TCP socket whose bytes are counted. */
  counters?: net.Socket;
}

function remoteOf(address: string | undefined, port: number | undefined): SocketState["remote"] {
  // A zone names an interface of this host and is no part of the address.
  const remoteAddress = address?.split("%")[0] ?? "";
  return net.isIP(remoteAddress) === 0 || port === undefined ? undefined : { remoteAddress, remotePort: port };
}

/** The state of a connection to `host` before its socket exists. */
function dialing(host: string, port: number): SocketState {
  return net.isIP(host) === 0 ? { phase: "dns" } : { phase: "tcp_connect", remote: remoteOf(host, port) };
}

/** Follows the TCP connection of `tcp` into `state`; `secure` says a TLS handshake follows it. */
function watchTcp(tcp: net.Socket, state: SocketState, port: number, secure: boolean): void {
  state.counters = tcp;
  const resolved = (address: string) => {
    state.phase = "tcp_connect";
    state.remote = remoteOf(address, port) ?? state.remote;
  };
  tcp.on("lookup", (error, address) => {
    if (error === null && state.remote === undefined) resolved(address);
  });
  tcp.on("connectionAttempt", resolved);
  tcp.once("connect", () => {
    state.phase = secure ? "tls_handshake" : "connected";
    state.remote = remoteOf(tcp.remoteAddress, tcp.remotePort) ?? state.remote;
  });
}

/** Follows the handshake of `socket` into `state`. */
function watchTls(socket: tls.TLSSocket, state: SocketState): void {
  socket.once("secureConnect", () => {
    const version = socket.getProtocol();
    state.phase = "connected";
    if (version === "TLSv1.2" || version === "TLSv1.3") state.tlsVersion = version;
    if (typeof socket.alpnProtocol === "string") state.alpn = socket.alpnProtocol;
  });
}

/** The byte stream TLS runs over, so that the counters stay those of `tcp` however the connection ends. */
function carrier(tcp: net.Socket): Duplex {
  const stream = new Duplex({
    read: () => void tcp.resume(),
    write: (chunk: Buffer, _encoding, done) => {
      // The peer's end already ended `tcp`: the connection is closing and takes no more bytes.
      if (tcp.writableEnded) return done();
      tcp.write(chunk, (error) => done(error ? (tcp.errored ?? error) : null));
    },
    final: (done) => {
      // TLS is ending. Bytes it reads now can make it write, as a handshake does, and Node aborts the
      // process on a TLS write during its shutdown: what still arrives is dropped, up to the peer's end.
      stream.removeAllListeners("data");
      stream.resume();
      tcp.end(() => done());
    },
    destroy: (error, done) => {
      tcp.destroy();
      done(error);
    },
  });
  tcp.on("data", (chunk: Buffer) => {
    if (!stream.push(chunk)) tcp.pause();
  });
  tcp.once("end", () => stream.push(null));
  tcp.on("error", (error) => stream.destroy(error));
  tcp.once("close", () => {
    // After an end the bytes still buffered are read first.
    if (!tcp.readableEnded) stream.destroy();
  });
  return stream;
}

/** One call on one connection: what it adds to the connection's state. */
interface Attempt {
  readonly socket: SocketState | null;
  /** The connection was established before this call picked it. */
  readonly reused: boolean;
  /** The request's END_STREAM was handed to the connection. */
  sent: boolean;
  /** The response head arrived. */
  headed: boolean;
}

/** The facts of `attempt` as they stand now. */
function wireOf(attempt: Attempt, h2Code?: number): ExchangeWire | undefined {
  const state = attempt.socket;
  if (state === null) return undefined;
  const connected = state.phase === "connected";
  const progress = attempt.headed ? "after_response_head" : attempt.sent ? "after_request_write" : "before_request_write";
  const bytesWritten = state.counters?.bytesWritten;
  const bytesRead = state.counters?.bytesRead;
  // Bytes are counted from the moment TCP connected.
  const counted = connected || state.phase === "tls_handshake";
  return {
    stage: connected ? `${attempt.reused ? "reused_" : ""}${progress}` : state.phase,
    ...state.remote,
    ...(state.tlsVersion === undefined ? {} : { tlsVersion: state.tlsVersion }),
    ...(state.alpn === undefined ? {} : { alpn: state.alpn }),
    ...(counted && Number.isSafeInteger(bytesWritten) ? { bytesWritten } : {}),
    ...(counted && Number.isSafeInteger(bytesRead) ? { bytesRead } : {}),
    ...(h2Code === undefined || h2Code === 0 ? {} : { h2Code }),
  };
}

/**
 * `reason` carrying `wire`. One connection error reaches every stream of its
 * session, so a reason that already carries facts is copied, not overwritten.
 */
function stating(reason: unknown, wire: ExchangeWire | undefined): unknown {
  if (wire === undefined || !(reason instanceof Error || reason instanceof DOMException)) return reason;
  if (!("wire" in reason)) return Object.assign(reason, { wire });
  const copy = new Error(reason.message, { cause: reason });
  copy.name = reason.name;
  const { code, neverRan } = reason as { code?: unknown; neverRan?: unknown };
  return Object.assign(copy, { wire }, code === undefined ? {} : { code }, neverRan === undefined ? {} : { neverRan });
}

/** Hands the facts of an attempt the caller abandons to the core. */
function record(request: ExchangeRequest, wire: ExchangeWire | undefined): void {
  if (wire === undefined) return;
  try {
    request.recordWire?.(wire);
  } catch {
    // Recording never fails a call or keeps its stream from being torn down.
  }
}

/** Rejects with an AbortError when `signal` aborts first, after `abandoned` stated it. */
function until<T>(work: Promise<T>, signal: AbortSignal, abandoned: () => unknown): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(abandoned());
    signal.addEventListener("abort", onAbort, { once: true });
    work.then(resolve, reject).finally(() => signal.removeEventListener("abort", onAbort));
  });
}

function cancelStream(stream: http2.ClientHttp2Stream): void {
  if (!stream.closed) stream.close(http2.constants.NGHTTP2_CANCEL);
}

/** The peer chain as DER, leaf first, each issuer until one repeats. */
function chainOf(leaf: tls.DetailedPeerCertificate): Uint8Array[] {
  const chain: Uint8Array[] = [];
  const seen = new Set<tls.DetailedPeerCertificate>();
  let previous: Buffer | undefined;
  for (let at: tls.DetailedPeerCertificate | undefined = leaf; at !== undefined && !seen.has(at); at = at.issuerCertificate) {
    if (previous?.equals(at.raw) === true) break;
    seen.add(at);
    chain.push(new Uint8Array(at.raw));
    previous = at.raw;
  }
  return chain;
}

function digestOf(parts: ReadonlyArray<string | null>): string {
  return createHash("sha256").update(JSON.stringify(parts)).digest("hex");
}

/** What distinguishes one connect from another; the generation and the TLS material are not part of it. */
function connectOf(connect: ExchangeConnect, guarded: boolean): string {
  if ("unix" in connect) return JSON.stringify(["unix", connect.unix]);
  const { host, port, servername, tls: material } = connect.tcp;
  return JSON.stringify(["tcp", material !== null, guarded, host, port, servername]);
}

function materialOf(connect: ExchangeConnect): string {
  if ("unix" in connect || connect.tcp.tls === null) return "";
  const { ca, cert, key } = connect.tcp.tls;
  return digestOf([ca, cert, key]);
}

function authorityOf(host: string, port: number, secure: boolean): string {
  return `${secure ? "https" : "http"}://${host.includes(":") ? `[${host}]` : host}:${port}`;
}

const PEER_DESTINATION_REFUSED = "PEER_DESTINATION_REFUSED";

function refusedDestination(reason: string): Error {
  return Object.assign(new Error(reason), { code: PEER_DESTINATION_REFUSED });
}

/** A lookup that resolves every address of the host and refuses the connection when any is refused. */
function guardedLookup(admit: (address: string) => string | undefined): net.LookupFunction {
  return (hostname, options, callback) => {
    dns.lookup(hostname, { ...options, all: true }, (error, addresses) => {
      if (error !== null) return callback(error, "", 0);
      for (const { address } of addresses) {
        const refusal = admit(address);
        if (refusal !== undefined) return callback(refusedDestination(refusal), "", 0);
      }
      if (options.all === true) return callback(null, addresses);
      const [first] = addresses;
      return callback(null, first.address, first.family);
    });
  };
}

/** The TLS socket of one connection. `hold` is the request's peer check, dropped as soon as the handshake ended. */
function secureSocket(host: string, port: number, servername: string, material: TlsMaterial, hold: { admit: ExchangeRequest["peerAdmissible"] }, destination: ExchangeRequest["destinationAdmissible"], state: SocketState): tls.TLSSocket {
  // The check's owner may free it while the dial is still running, and it then throws: that refuses the destination.
  const check: ExchangeRequest["destinationAdmissible"] =
    destination === null
      ? null
      : (address) => {
          try {
            return destination(address);
          } catch (error) {
            return error instanceof Error ? error.message : String(error);
          }
        };
  const options: tls.ConnectionOptions = {
    host,
    port,
    servername: net.isIP(host) === 0 ? servername : undefined,
    ca: material.ca ?? undefined,
    cert: material.cert ?? undefined,
    key: material.key ?? undefined,
    ALPNProtocols: ["h2"],
    minVersion: "TLSv1.2",
    ciphers: CIPHERS,
    // No session tickets and no `session` option: every connection is a full handshake.
    secureOptions: cryptoConstants.SSL_OP_NO_TICKET,
    rejectUnauthorized: true,
  };
  if (hold.admit !== null) {
    // Node calls this only after the chain verified against `ca`. An SVID names no DNS host, so it replaces the hostname check.
    options.checkServerIdentity = (_hostname, peer) => {
      const admit = hold.admit;
      if (admit === null) return new Error("the peer check is no longer available");
      try {
        const refusal = admit(chainOf(peer as tls.DetailedPeerCertificate));
        return refusal === undefined ? undefined : new Error(refusal);
      } catch (error) {
        return error instanceof Error ? error : new Error(String(error));
      }
    };
  }
  if (check !== null) {
    options.lookup = guardedLookup(check);
    const refusal = net.isIP(host) === 0 ? undefined : check(host);
    if (refusal !== undefined) {
      // An IP literal is never looked up: refuse it before any socket is opened.
      const refused = new tls.TLSSocket(new net.Socket());
      process.nextTick(() => refused.destroy(refusedDestination(refusal)));
      return refused;
    }
  }
  const tcp = net.connect({ host, port, lookup: options.lookup });
  watchTcp(tcp, state, port, true);
  if (check !== null) {
    // Listens before TLS queues its first bytes, so a refused destination is sent none.
    tcp.once("connect", () => {
      const refusal = check(tcp.remoteAddress ?? "");
      if (refusal !== undefined) tcp.destroy(refusedDestination(refusal));
    });
  }
  const socket = tls.connect({ ...options, socket: carrier(tcp) });
  watchTls(socket, state);
  // As a TCP socket: the end of the peer ends this side too.
  socket.allowHalfOpen = false;
  // A TLS socket over a stream holds no handle: the process is held by the TCP socket.
  let held = true;
  const keep = (want: boolean) => () => {
    held = want;
    if (want) tcp.ref();
    else tcp.unref();
    return socket;
  };
  socket.ref = keep(true);
  socket.unref = keep(false);
  // Each address the dial tries has a handle of its own, referenced until told otherwise.
  tcp.once("connect", () => {
    if (!held) tcp.unref();
  });
  socket.once("close", () => tcp.destroy());
  const release = () => {
    hold.admit = null;
  };
  socket.once("secureConnect", () => {
    release();
    if (socket.alpnProtocol !== "h2") socket.destroy(new Error("the peer did not negotiate h2"));
  });
  socket.once("error", release);
  socket.once("close", release);
  return socket;
}

/** The sessions a peer ended with a GOAWAY carrying an error: it says nothing about what ran. */
const failedByPeer = new WeakSet<http2.ClientHttp2Session>();
/** The sessions a GOAWAY reached, whatever its code. */
const toldToGoAway = new WeakSet<http2.ClientHttp2Session>();

function open(request: ExchangeRequest): Entry {
  const { connect } = request;
  let session: http2.ClientHttp2Session;
  let state: SocketState | null = null;
  if ("unix" in connect) {
    const path = connect.unix;
    session = http2.connect("http://localhost", { createConnection: () => net.connect({ path }) });
    // The stream it carries is read forever and must not keep the process alive.
    session.unref();
  } else {
    const { host, port, servername, tls: material } = connect.tcp;
    const hold = { admit: request.peerAdmissible };
    // The connection factory outlives the handshake; it must not keep the whole request (and its peer check) reachable.
    const destination = request.destinationAdmissible;
    const seen = dialing(host, port);
    state = seen;
    session =
      material === null
        ? http2.connect(authorityOf(host, port, false), {
            createConnection: () => {
              const socket = net.connect({ host, port });
              watchTcp(socket, seen, port, false);
              return socket;
            },
          })
        : http2.connect(authorityOf(host, port, true), { createConnection: () => secureSocket(host, port, servername, material, hold, destination, seen) });
  }
  const ready = new Promise<void>((resolve, reject) => {
    session.once("connect", () => resolve());
    session.once("error", reject);
    session.once("close", () => reject(new Error("the connection closed before it was ready")));
  });
  ready.catch(() => undefined);
  // Failures reach the calls through `ready` and their streams.
  session.on("error", () => undefined);
  session.on("goaway", (code: number) => {
    toldToGoAway.add(session);
    if (code !== http2.constants.NGHTTP2_NO_ERROR) failedByPeer.add(session);
  });
  return { generation: request.generation, session, ready, socket: state, active: 0, waiting: 0, retired: false };
}

function outgoing(request: ExchangeRequest): http2.OutgoingHttpHeaders {
  const headers: http2.OutgoingHttpHeaders = { ":method": request.method, ":path": request.path };
  for (const [name, value] of request.headers) {
    const earlier = headers[name];
    headers[name] = earlier === undefined ? value : [...(Array.isArray(earlier) ? earlier : [String(earlier)]), value];
  }
  // A pooled session is shared: an indexed value would stay in its dynamic table.
  if (request.sensitive !== undefined) Object.assign(headers, { [http2.sensitiveHeaders]: [...request.sensitive] });
  return headers;
}

function incoming(head: http2.IncomingHttpHeaders): Array<[string, string]> {
  const out: Array<[string, string]> = [];
  for (const [name, value] of Object.entries(head)) {
    if (name.startsWith(":") || value === undefined) continue;
    for (const each of Array.isArray(value) ? value : [value]) out.push([name, each]);
  }
  return out;
}

/**
 * Keeps the process alive while a call uses the session, and lets it exit once
 * the session is idle. A call holds the session while it connects and while its
 * body is being read; `hold(false)` lets go of it, `hold(true)` takes it again.
 * A session nobody holds is unreferenced at once: it stays pooled for the next
 * call and does not keep the process alive. A background call never holds it. The Workload API
 * session is never held: it is read for the life of the process and unreferenced when opened.
 */
function retain(request: ExchangeRequest, entry: Entry): (held: boolean) => void {
  if ("unix" in request.connect || request.background) {
    // A session this call opened is still referenced; one another call holds stays so.
    if (entry.active === 0 && !entry.session.destroyed) entry.session.unref();
    return () => undefined;
  }
  let held = false;
  const hold = (want: boolean) => {
    if (want === held) return;
    held = want;
    if (want) {
      entry.active += 1;
      entry.session.ref();
      return;
    }
    entry.active -= 1;
    if (entry.active === 0 && !entry.session.destroyed) entry.session.unref();
  };
  hold(true);
  return hold;
}

/**
 * Marks a rejection of a request the peer provably did not process. It states a
 * fact about the stream; what follows from it is the core's to decide.
 */
function neverRan(reason: unknown): unknown {
  const error = reason instanceof Error ? reason : new Error(String(reason));
  return Object.assign(error, { neverRan: true });
}

/** Opens the stream of `request` on an established session. */
function streamOn(session: http2.ClientHttp2Session, request: ExchangeRequest): http2.ClientHttp2Stream {
  try {
    return session.request(outgoing(request), { endStream: request.body.byteLength === 0 });
  } catch (error) {
    // A session that closed or was told to go away opens no stream: nothing was sent.
    throw session.closed || session.destroyed ? neverRan(error) : error;
  }
}

/** Sends the request on `session` and answers once the head arrived; the body streams on. */
function send(session: http2.ClientHttp2Session, request: ExchangeRequest, attempt: Attempt, hold: (held: boolean) => void, done: () => void): Promise<ExchangeResponse> {
  const { signal } = request;
  const stream = streamOn(session, request);
  stream.once("finish", () => {
    attempt.sent = true;
  });
  if (request.body.byteLength > 0) stream.end(request.body);

  let rejectHead: (reason: unknown) => void = () => undefined;
  const head = new Promise<http2.IncomingHttpHeaders>((resolve, reject) => {
    rejectHead = reject;
    stream.once("response", (headers) => {
      attempt.headed = true;
      resolve(headers);
    });
  });
  let trailers: Array<[string, string]> = [];
  stream.once("trailers", (received) => {
    trailers = incoming(received);
  });
  let bodyOpen = true;
  let ended = false;
  // The exchange ended, by its body's end or a failure: there is nothing left to abandon.
  let over = false;
  // This client gave the stream up, so the code it closes with is not the peer's.
  let cancelled = false;
  let failBody: (reason: unknown) => void = () => undefined;
  const fail = (reason: unknown, wire = wireOf(attempt, stream.rstCode)) => {
    over = true;
    // The peer refused the stream, or its clean GOAWAY excluded it.
    const refused = !failedByPeer.has(session) && stream.rstCode === http2.constants.NGHTTP2_REFUSED_STREAM;
    const reset = !cancelled && !session.destroyed && !toldToGoAway.has(session) && (stream.rstCode ?? 0) !== 0;
    const stated = stating(reason, reset && wire !== undefined ? { ...wire, streamReset: true as const } : wire);
    rejectHead(refused ? neverRan(stated) : stated);
    failBody(stated);
  };
  /** Gives the stream up for the caller: its facts are read and recorded before it is torn down. */
  const abandon = (): ExchangeWire | undefined => {
    const wire = wireOf(attempt);
    if (!over) record(request, wire);
    over = true;
    cancelled = true;
    cancelStream(stream);
    return wire;
  };

  const body = new ReadableStream<Uint8Array>(
    {
      start(controller) {
        failBody = (reason) => {
          if (!bodyOpen) return;
          bodyOpen = false;
          controller.error(reason);
        };
        stream.on("data", (chunk: Buffer) => {
          if (!bodyOpen) return;
          controller.enqueue(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength));
          if ((controller.desiredSize ?? 1) <= 0) {
            // Nobody is reading: a body dropped unread must not keep the process alive.
            stream.pause();
            hold(false);
          }
        });
        stream.on("end", () => {
          // Node ends the readable side of a stream the peer reset or a dropped connection took, too.
          const reset = stream.rstCode ?? 0;
          if (reset !== 0) {
            fail(new Error(`the stream closed before it ended (code ${reset})`));
            return;
          }
          ended = true;
          over = true;
          if (!bodyOpen) return;
          bodyOpen = false;
          controller.close();
        });
      },
      pull() {
        hold(!stream.closed);
        stream.resume();
      },
      cancel() {
        bodyOpen = false;
        abandon();
      },
    },
    { highWaterMark: 1 },
  );

  const onAbort = () => {
    const wire = abandon();
    fail(abortError(), wire);
  };
  signal.addEventListener("abort", onAbort, { once: true });
  stream.on("error", (error) => fail(error));
  stream.once("close", () => {
    signal.removeEventListener("abort", onAbort);
    if (!ended) fail(new Error(`the stream closed before it ended (code ${stream.rstCode ?? "none"})`));
    done();
  });
  if (signal.aborted) onAbort();

  return head.then((headers) => ({ status: Number(headers[":status"]), headers: incoming(headers), body, trailers: () => trailers }));
}

// Read on every call: the platform rotates the files the core asks for.
async function readText(path: string): Promise<string | null> {
  try {
    return await readFile(path, "utf8");
  } catch {
    return null;
  }
}

// Read on every call, so the core sees the environment as it is now.
function readEnv(name: string): string | null {
  return process.env[name] ?? null;
}

async function isSocket(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isSocket();
  } catch {
    return false;
  }
}

function unixLine(path: string, line: Uint8Array, maxLine: number, signal: AbortSignal): Promise<string> {
  return new Promise((resolve, reject) => {
    const failure = (code: string, message: string) => Object.assign(new Error(message), { code });
    let connection: net.Socket;
    try {
      connection = net.createConnection({ path });
    } catch (cause) {
      reject(failure("CONNECT", (cause as Error).message));
      return;
    }
    const received: Buffer[] = [];
    let length = 0;
    let connected = false;
    let settled = false;
    const settle = (outcome: () => void) => {
      if (settled) return;
      settled = true;
      signal.removeEventListener("abort", onAbort);
      connection.destroy();
      outcome();
    };
    const fail = (code: string, message: string) => settle(() => reject(failure(code, message)));
    const onAbort = () => fail("ABORTED", "the call was aborted");
    signal.addEventListener("abort", onAbort, { once: true });
    connection.once("connect", () => {
      connected = true;
      connection.write(line);
    });
    connection.on("data", (chunk: Buffer) => {
      const end = chunk.indexOf(0x0a);
      const part = end < 0 ? chunk : chunk.subarray(0, end);
      received.push(part);
      length += part.length;
      if (length > maxLine) {
        fail("TOO_LONG", "the answer is too long");
      } else if (end >= 0) {
        settle(() => {
          try {
            resolve(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(Buffer.concat(received)));
          } catch {
            reject(failure("IO", "the answer is not UTF-8"));
          }
        });
      }
    });
    connection.on("error", (cause) => fail(connected ? "IO" : "CONNECT", cause.message));
    connection.once("close", () => fail("CLOSED", "closed without answering"));
    if (signal.aborted) onAbort();
  });
}

interface PgClient {
  readonly connection: { readonly stream: { destroy(): void } };
  connect(): Promise<unknown>;
  query(config: object): Promise<{ fields: Array<{ name: string }>; rows: Array<Array<string | null>>; rowCount: number | null }>;
  end(): Promise<void>;
  on(event: "error", listener: (error: Error) => void): void;
}

interface SqlState {
  readonly client: PgClient;
  lost: string | null;
}

const sqlStates = new WeakMap<SqlConnection, SqlState>();

function sqlFailure(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

// Only a server's answer carries a severity; a socket error's `code` is no SQLSTATE.
function serverAnswer(error: unknown): { code: string; severity: string } | null {
  const { code, severity } = error as { code?: unknown; severity?: unknown };
  return typeof code === "string" && typeof severity === "string" ? { code, severity } : null;
}

function lose(connection: SqlConnection, state: SqlState, message: string): void {
  if (state.lost !== null) return;
  state.lost = message;
  process.stderr.write(`[pg-connection] ${connection.label} lost: ${message}\n`);
}

async function sqlConnect(url: string, options: SqlConnectOptions): Promise<SqlConnection> {
  let Client: new (config: object) => PgClient;
  try {
    // Loaded on first use: `pg` is an optional peer.
    Client = (await import("pg" as string)).default.Client;
  } catch (cause) {
    throw sqlFailure("UNAVAILABLE", (cause as Error).message);
  }
  const connection: SqlConnection = Object.freeze({ label: options.label });
  try {
    const client = new Client({
      connectionString: url,
      application_name: options.applicationName ?? undefined,
      connectionTimeoutMillis: options.connectTimeoutMs ?? 0,
    });
    const state: SqlState = { client, lost: null };
    client.on("error", (error) => lose(connection, state, error.message));
    await client.connect();
    sqlStates.set(connection, state);
    return connection;
  } catch (cause) {
    throw sqlFailure(serverAnswer(cause)?.code ?? "CONNECT", (cause as Error).message);
  }
}

async function sqlQuery(connection: SqlConnection, sql: string, params: ReadonlyArray<string | null>, signal: AbortSignal): Promise<SqlRows> {
  const state = sqlStates.get(connection);
  if (state === undefined || state.lost !== null) throw sqlFailure("CLOSED", state?.lost ?? "the connection is closed");
  const aborted = () => sqlFailure("ABORTED", "the call was aborted");
  if (signal.aborted) throw aborted();
  const onAbort = () => {
    lose(connection, state, aborted().message);
    state.client.connection.stream.destroy();
  };
  signal.addEventListener("abort", onAbort, { once: true });
  try {
    const result = await state.client.query({
      text: sql,
      values: params,
      rowMode: "array",
      // One statement per call, with or without parameters.
      queryMode: "extended",
      // Every cell stays the text the server sent.
      types: { getTypeParser: () => (value: string) => value },
    });
    return { columns: result.fields.map((field) => field.name), rows: result.rows, affected: result.rowCount };
  } catch (cause) {
    if (signal.aborted) throw aborted();
    const message = (cause as Error).message;
    const answer = serverAnswer(cause);
    if (answer === null) throw sqlFailure(state.lost === null ? "IO" : "CLOSED", message);
    if (answer.severity === "FATAL" || answer.severity === "PANIC") lose(connection, state, message);
    throw sqlFailure(answer.code, message);
  } finally {
    signal.removeEventListener("abort", onAbort);
  }
}

async function sqlEnd(connection: SqlConnection): Promise<string | null> {
  const state = sqlStates.get(connection);
  if (state === undefined) return null;
  sqlStates.delete(connection);
  // A connection already gone has nothing left to end; its loss is the answer.
  await state.client.end().catch(() => undefined);
  return state.lost;
}

/** A fresh exchange with its own session pool. */
export function createNodeExchange(): NodeExchange {
  const groups = new Map<string, Group>();

  /** The session that serves `request`, and whether the pool keeps it. */
  function sessionFor(request: ExchangeRequest): { entry: Entry; pooled: boolean; reused: boolean; forget: () => void } {
    const key = JSON.stringify([request.owner, connectOf(request.connect, request.destinationAdmissible !== null), request.peers]);
    let group = groups.get(key);
    if (group === undefined) {
      group = { owner: request.owner, newest: request.generation, entries: new Map() };
      groups.set(key, group);
    }
    // A request minted under an older generation than one already seen is served by a session of its own.
    if (request.generation < group.newest) return { entry: open(request), pooled: false, reused: false, forget: () => undefined };
    if (request.generation > group.newest) {
      group.newest = request.generation;
      for (const [name, older] of group.entries) {
        if (older.generation >= group.newest) continue;
        // The calls in flight finish on it; no new call is served from it.
        group.entries.delete(name);
        retire(older);
      }
    }
    const name = `${request.generation}:${materialOf(request.connect)}`;
    const existing = group.entries.get(name);
    const entries = group.entries;
    const forgetting = (kept: Entry) => () => {
      if (entries.get(name) === kept) entries.delete(name);
    };
    if (existing !== undefined && !existing.session.closed && !existing.session.destroyed) {
      // A call that joins a dial in progress reports the dial's own stages.
      return { entry: existing, pooled: true, reused: existing.socket?.phase === "connected", forget: forgetting(existing) };
    }
    const entry = open(request);
    entries.set(name, entry);
    const drop = forgetting(entry);
    entry.session.once("close", drop);
    entry.ready.catch(drop);
    return { entry, pooled: true, reused: false, forget: drop };
  }

  function release(owner: string): void {
    for (const [key, group] of groups) {
      if (group.owner !== owner) continue;
      groups.delete(key);
      // The calls in flight finish, those still waiting on a dial included.
      for (const entry of group.entries.values()) retire(entry);
    }
  }

  const call = async (request: ExchangeRequest): Promise<ExchangeResponse> => {
    if (request.signal.aborted) throw abortError();
    const { entry, pooled, reused, forget } = sessionFor(request);
    const attempt: Attempt = { socket: entry.socket, reused, sent: false, headed: false };
    const hold = retain(request, entry);
    entry.waiting += 1;
    try {
      await until(entry.ready, request.signal, () => {
        const wire = wireOf(attempt);
        record(request, wire);
        return stating(abortError(), wire);
      });
      return await send(entry.session, request, attempt, hold, () => {
        hold(false);
        if (!pooled) entry.session.close();
      });
    } catch (error) {
      hold(false);
      if (!pooled) entry.session.destroy();
      else if ((error as { neverRan?: boolean }).neverRan === true) {
        // No later call is served from this connection; the calls on it finish.
        forget();
        retire(entry);
      }
      // A failure of the stream already states its facts; one before the stream states them here.
      throw error instanceof Error && "wire" in error ? error : stating(error, wireOf(attempt));
    } finally {
      entry.waiting -= 1;
      drain(entry);
    }
  };
  // Frozen: what is installed in the slot, `release` included, cannot be replaced.
  const exchange: Exchange = Object.freeze(Object.assign(call, { release, keysPeers: true as const, readText, readEnv, isSocket, unixLine, sqlConnect, sqlQuery, sqlEnd }));

  return {
    exchange,
    close() {
      for (const group of groups.values()) for (const entry of group.entries.values()) entry.session.destroy();
      groups.clear();
    },
  };
}

/**
 * Installs one exchange in {@link EXCHANGE_SLOT}, read-only and permanent: the
 * property is neither writable nor configurable, so no later code in the
 * process can replace or remove the function every call crosses the process
 * boundary through. The first install wins; a second call finds the slot
 * defined, whatever it holds, and leaves it as it is.
 */
export function installNodeExchange(): void {
  if (Object.getOwnPropertyDescriptor(globalThis, EXCHANGE_SLOT) !== undefined) return;
  Object.defineProperty(globalThis, EXCHANGE_SLOT, {
    value: createNodeExchange().exchange,
    writable: false,
    configurable: false,
    enumerable: false,
  });
}

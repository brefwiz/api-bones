// SPDX-License-Identifier: MIT
//
// The operator's peer: a caller holding a credential and no workload identity.
// The rule is the one of `HttpTransport::operator` in `api-bones-transport`,
// run as its WASM build; this module is the Node host around it.

import { constants, createPublicKey, verify } from "node:crypto";
import dns from "node:dns";
import { readFileSync } from "node:fs";
import type { LookupFunction } from "node:net";
import type { DetailedPeerCertificate, PeerCertificate } from "node:tls";

import { Code, ConnectError, type Interceptor } from "@connectrpc/connect";
import { SpiffeError } from "@brefwiz/spiffe-client";

import { refusal } from "./in-fleet.js";
import { localRefusal } from "./local-refusal.js";
import type { NodeTlsOptions } from "./node-diagnostics.js";

/**
 * The fleet peer of an operator: who may answer for the host of the base URL
 * when the caller sends it its `authorization` and holds no identity.
 */
export interface OperatorPeer {
  /** PEM bundle of the CA certificates that are the only trust of the connection. */
  bundle: string;
  /**
   * The SPIFFE ID that alone admits the server: it is the leaf's one URI
   * subjectAltName, signed by a root of the bundle directly or through
   * intermediates that may vouch for it (the bare trust domain or the ID's
   * organization). The host name then admits nothing. Omitted, the host name and its path decide alone.
   */
  serverId?: string;
}

type OperatorCore = typeof import("./operator-core/api_bones_transport.js");

let loading: Promise<OperatorCore> | undefined;

/** The operator rule, loaded by the first transport that needs it. */
function operatorCore(): Promise<OperatorCore> {
  return (loading ??= import("./operator-core/api_bones_transport.js").then((core) => {
    const wasm = new URL("./operator-core/api_bones_transport_bg.wasm", import.meta.url);
    core.initSync({ module: readFileSync(wasm) });
    return core;
  }));
}

/** A refusal of the rule, stated as `CODE: detail`. */
function refused(stated: string): ConnectError {
  const [code = "", ...detail] = stated.split(": ");
  const unavailable = code === "PEER_ANCHOR_REFUSED" || code === "PEER_IDENTITY_REFUSED";
  return localRefusal(refusal(code, unavailable ? Code.Unavailable : Code.FailedPrecondition, detail.join(": ")));
}

/** Verifies one signature of a chain for the rule. */
function verifies(hash: string | null, pss: boolean, spki: Uint8Array, message: Uint8Array, signature: Uint8Array): boolean {
  const key = createPublicKey({ key: Buffer.from(spki), format: "der", type: "spki" });
  const padding = { padding: constants.RSA_PKCS1_PSS_PADDING, saltLength: constants.RSA_PSS_SALTLEN_DIGEST };
  return verify(hash, message, pss ? { key, ...padding } : key, signature);
}

/** The chain of `cert` as DER, leaf first. */
function chainOf(cert: PeerCertificate): Uint8Array[] {
  const chain: Uint8Array[] = [];
  const seen = new Set<string>();
  let node = cert as DetailedPeerCertificate | undefined;
  while (node?.raw !== undefined && !seen.has(node.fingerprint256)) {
    seen.add(node.fingerprint256);
    chain.push(new Uint8Array(node.raw));
    node = node.issuerCertificate;
  }
  return chain;
}

/**
 * Every code Node gives a chain its TLS stack did not verify. `UNSPECIFIED`
 * stands for each verdict Node has no name for, a name constraint among them.
 * `HOSTNAME_MISMATCH` is absent: the host name is `checkServerIdentity`'s.
 */
const UNVOUCHED_CHAIN = new Set([
  "UNABLE_TO_GET_ISSUER_CERT",
  "UNABLE_TO_GET_CRL",
  "UNABLE_TO_DECRYPT_CERT_SIGNATURE",
  "UNABLE_TO_DECRYPT_CRL_SIGNATURE",
  "UNABLE_TO_DECODE_ISSUER_PUBLIC_KEY",
  "CERT_SIGNATURE_FAILURE",
  "CRL_SIGNATURE_FAILURE",
  "CERT_NOT_YET_VALID",
  "CERT_HAS_EXPIRED",
  "CRL_NOT_YET_VALID",
  "CRL_HAS_EXPIRED",
  "ERROR_IN_CERT_NOT_BEFORE_FIELD",
  "ERROR_IN_CERT_NOT_AFTER_FIELD",
  "ERROR_IN_CRL_LAST_UPDATE_FIELD",
  "ERROR_IN_CRL_NEXT_UPDATE_FIELD",
  "DEPTH_ZERO_SELF_SIGNED_CERT",
  "SELF_SIGNED_CERT_IN_CHAIN",
  "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
  "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
  "CERT_CHAIN_TOO_LONG",
  "CERT_REVOKED",
  "INVALID_CA",
  "PATH_LENGTH_EXCEEDED",
  "INVALID_PURPOSE",
  "CERT_UNTRUSTED",
  "CERT_REJECTED",
  "UNSPECIFIED",
]);

/** What a transport is composed on in place of a URL the rule refuses. */
const UNDIALED = "https://refused.invalid";

const unvouched = (host: string) =>
  localRefusal(refusal("PEER_ANCHOR_REFUSED", Code.Unavailable, `the anchor does not vouch for ${host}`));

/**
 * `failure` as `PEER_ANCHOR_REFUSED`, its causes kept, where the TLS stack
 * refused the peer's chain; anything else unchanged.
 */
function anchorRefusal(failure: unknown, host: string): unknown {
  // `Error.cause` is outside the package's ES2021 lib, hence the cast.
  for (let node = failure, depth = 0; node instanceof Error && depth < 10; node = (node as { cause?: unknown }).cause, depth++) {
    if (!UNVOUCHED_CHAIN.has((node as NodeJS.ErrnoException).code ?? "")) continue;
    const refused = unvouched(host);
    refused.cause = ConnectError.from(failure).cause;
    return refused;
  }
  return failure;
}

/**
 * The connection options and the call guard of an operator transport to
 * `baseUrl`, and the URL to compose it on. No client certificate is among them.
 * A base URL the rule refuses is refused by each call, as in Rust, and is
 * composed on a URL nothing dials.
 *
 * @throws {SpiffeError} `invalid_peer_id`, before any connection.
 * @throws {ConnectError} `UNUSABLE_ANCHOR` for a bundle that is no anchor,
 * before any connection.
 */
export async function operatorPeerConnection(
  baseUrl: string,
  { bundle, serverId }: OperatorPeer,
): Promise<{ baseUrl: string; tls: NodeTlsOptions; guard: Interceptor }> {
  const core = await operatorCore();
  const badId = serverId === undefined ? undefined : core.check_operator_server_id(serverId);
  if (badId !== undefined) throw new SpiffeError(badId, "invalid_peer_id");
  let anchor: InstanceType<OperatorCore["OperatorAnchor"]>;
  try {
    anchor = new core.OperatorAnchor(bundle);
  } catch (failure) {
    throw refused((failure as Error).message);
  }
  /** The live roots; a call under an expired anchor never leaves. */
  const live = (): string => {
    try {
      return anchor.live_pem();
    } catch (failure) {
      throw refused((failure as Error).message);
    }
  };
  let ca = bundle;
  try {
    ca = live();
  } catch {
    // Every root has expired: each call states it, and `judge` admits nothing.
  }
  // The URL is judged as written, before `URL` reads it: a port that is no port
  // number is the rule's refusal, not a parse failure.
  const badUrl = core.check_operator_url(baseUrl);
  const composed = badUrl === undefined ? baseUrl : UNDIALED;
  const host = new URL(composed).hostname.replace(/\.+$/, "");

  /** Resolves as the system does; one address never dialed refuses the name. */
  const lookup: LookupFunction = (hostname, options, callback) => {
    dns.lookup(hostname, { ...options, all: true }, (error, addresses) => {
      if (error) return callback(error, "");
      const barred = addresses.map(({ address }) => core.check_operator_address(address)).find((r) => r !== undefined);
      const [first] = addresses;
      if (barred !== undefined || first === undefined) {
        const failure = refused(barred ?? `PEER_DESTINATION_REFUSED: ${hostname} has no address`);
        return callback(failure as Error as NodeJS.ErrnoException, "");
      }
      if (options.all) return callback(null, addresses);
      callback(null, first.address, first.family);
    });
  };

  const tls: NodeTlsOptions = {
    ca,
    rejectUnauthorized: true,
    minVersion: "TLSv1.2",
    lookup,
    checkServerIdentity: (_hostname, cert) => {
      const verdict = anchor.judge(chainOf(cert), host, serverId, verifies);
      return verdict === undefined ? undefined : refused(verdict);
    },
  };

  const guard: Interceptor = (next) => async (req) => {
    // Judged before the destination, and with no code, as in Rust.
    const other = core.check_operator_headers([...req.header.keys()]);
    if (other !== undefined) throw localRefusal(new ConnectError(other, Code.FailedPrecondition));
    if (badUrl !== undefined) throw refused(badUrl);
    live();
    try {
      return await next(req);
    } catch (failure) {
      throw anchorRefusal(failure, host);
    }
  };

  return { baseUrl: composed, tls, guard };
}

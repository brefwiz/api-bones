// SPDX-License-Identifier: MIT
//
// A browser transport for calling `public_write` methods: the anonymous write lane of a product's
// BFF. It carries no session cookie and no authorization header, so the lane sees only the
// page's own origin, the request and a proof of work. The key, the proof and the reading of a
// lane's proof demand are the Rust core's. A refusal is a `ConnectError`, the same shape every
// other Connect call in the platform raises.

import { create, fromJson, toJson, type JsonObject } from "@bufbuild/protobuf";
import { Code, ConnectError, type Transport } from "@connectrpc/connect";
import { createConnectTransport } from "@connectrpc/connect-web";

import { publicLaneUrl } from "./policy.js";
import {
  publicWriteKey,
  publicWritePolicy,
  publicWriteProof,
  publicWriteProofDemand,
} from "./public-write-core.js";
import { anonymous } from "./anonymous-fetch.js";
import { anonymousSession, inPreparation, preparedTransport } from "./platform-client.js";
import { makeConnectionFailureNormalizer, rpcIdentity } from "./retry.js";

export interface PublicWriteTransportOptions {
  /** The product's session mount; its write lane is derived beside it, as for public reads. */
  baseUrl: string;
  /** The product's generated method policy (`connect-method-policy.json`). */
  policy: unknown;
  /** Replaces the global `fetch`. */
  fetch?: typeof globalThis.fetch;
}

const PROOF_HEADER = "public-write-proof";

/** The caller's headers a public write keeps: the names the Rust transport keeps. */
const LANE_HEADERS = [
  "accept-encoding",
  "accept-language",
  "connect-protocol-version",
  "connect-timeout-ms",
  "content-type",
  "origin",
  "x-client-sdk",
];

/** The work and clock a refusal asks for, or `undefined` when the core reads no proof demand in it. */
async function demandOf(error: unknown) {
  if (!(error instanceof ConnectError)) return undefined;
  const connectCode = Code[error.code].replace(/(?!^)[A-Z]/g, "_$&").toLowerCase();
  for (const detail of error.details) {
    if (!("type" in detail) || !(detail.value instanceof Uint8Array)) continue;
    const demand = await publicWriteProofDemand({ connectCode, type: detail.type, value: detail.value });
    if (demand) return demand;
  }
  return undefined;
}

/**
 * A Connect transport for `public_write` unary methods, for use with `createClient`, or with `createPlatformClient` and the
 * generated platform clients built on it (it is bound to the anonymous session, so a read or paged call
 * through such a client, and a batch of any method, is refused before anything is sent). Every
 * call is an anonymous JSON POST on the product's public lane, carrying the proof of work its
 * policy declares. Of the caller's headers only protocol negotiation, `accept-language`,
 * `origin` and `x-client-sdk` are sent. A method declaring an idempotency key is keyed (the key is minted when the
 * request leaves its field empty, and kept across the one retry); a token read is sent as it
 * is. When the lane asks for another proof, the call is sent once more against the lane's clock
 * and difficulty. A method the policy does not grant as `public_write`, and every call under a
 * policy of an unsupported `schemaVersion`, is refused before anything is sent.
 */
export function createPublicWriteTransport(options: PublicWriteTransportOptions): Transport {
  const indexed = publicWritePolicy(options.policy);
  // Each call awaits the index and reports its rejection; this only marks it handled until then.
  indexed.catch(() => undefined);
  const inner = createConnectTransport({
    baseUrl: publicLaneUrl(options.baseUrl),
    useBinaryFormat: false,
    interceptors: [makeConnectionFailureNormalizer()],
    fetch: anonymous(options.fetch ?? globalThis.fetch.bind(globalThis)),
  });

  return preparedTransport({
    async unary(method, signal, timeoutMs, header, message, contextValues) {
      // A batch asks its transport to prepare headers by making the call; a write cannot be probed,
      // so it is refused before a key, a proof or a request exists.
      if (inPreparation(contextValues)) {
        throw new ConnectError("a public_write method cannot be batch-prepared", Code.Unimplemented);
      }
      const rpc = rpcIdentity(method);
      const { methods } = await indexed.catch((error: unknown) => {
        const unsupported = (error as { code?: unknown }).code === "UNSUPPORTED_POLICY_SCHEMA";
        throw ConnectError.from(error, unsupported ? Code.InvalidArgument : Code.Internal);
      });
      const policy = methods[rpc];
      if (!policy) {
        throw new ConnectError(`${rpc} is not a public_write method`, Code.InvalidArgument);
      }
      const body = toJson(method.input, create(method.input, message)) as JsonObject;
      const organization = body[policy.organizationJsonName];
      if (typeof organization !== "string" || organization === "") {
        throw new ConnectError(`${rpc} needs ${policy.organizationJsonName}`, Code.InvalidArgument);
      }
      let input = message;
      const keyField = policy.idempotencyKeyJsonName;
      let idempotencyKey = "";
      if (keyField !== "") {
        const given = body[keyField];
        if (typeof given === "string" && given !== "") {
          idempotencyKey = given;
        } else {
          idempotencyKey = await publicWriteKey();
          input = fromJson(method.input, { ...body, [keyField]: idempotencyKey });
        }
      }
      const submission = { rpc, organization, idempotencyKey };
      const callerHeaders = new Headers(header);
      const send = (proof: string) => {
        const headers = new Headers();
        for (const name of LANE_HEADERS) {
          const value = callerHeaders.get(name);
          if (value !== null) headers.set(name, value);
        }
        // The core answers no header for more work than a lane may ask.
        if (proof !== "") headers.set(PROOF_HEADER, proof);
        return inner.unary(method, signal, timeoutMs, headers, input, contextValues);
      };
      const { difficultyBits } = policy;
      const first = difficultyBits === 0 ? "" : await publicWriteProof({ ...submission, difficultyBits });
      try {
        return await send(first);
      } catch (error) {
        const demand = await demandOf(error);
        if (!demand) throw error;
        const proof = await publicWriteProof({
          ...submission,
          difficultyBits: demand.difficultyBits,
          nowUnix: demand.serverTimeUnix,
        });
        if (proof === "") throw error;
        return send(proof);
      }
    },
    stream() {
      throw new ConnectError("a public_write method is unary", Code.Unimplemented);
    },
  }, anonymousSession);
}

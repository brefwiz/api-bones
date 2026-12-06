// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";
import {
  credentialAnswer,
  credentialPeers,
  hostOf,
  JsSpanSink,
  RUNTIME_BOUNDARY,
} from "../src/index.js";

type PeerHost = { credentialPeers?: () => Uint8Array };

function hostFor(credential: object): PeerHost {
  const session = { credential } as unknown as Parameters<typeof hostOf>[0];
  return hostOf(session, new JsSpanSink()) as unknown as PeerHost;
}

class Unpinned {
  [credentialAnswer](): Promise<Uint8Array> {
    return Promise.resolve(new Uint8Array());
  }
}

class Pinned extends Unpinned {
  readonly #peers = Uint8Array.from([8, 1]);

  [credentialPeers](): Uint8Array {
    return this.#peers;
  }
}

describe("a credential object's peers", () => {
  it("reach the core host as the bytes the object answers", () => {
    expect(hostFor(new Pinned()).credentialPeers?.()).toEqual(Uint8Array.from([8, 1]));
  });

  it("are not named on the host of an object without the member", () => {
    expect("credentialPeers" in hostFor(new Unpinned())).toBe(false);
  });
});

describe("the runtime's boundary", () => {
  it("is 3", () => {
    expect(RUNTIME_BOUNDARY).toBe(3);
  });
});

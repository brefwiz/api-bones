// SPDX-License-Identifier: MIT
import dns from "node:dns";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterAll, describe, expect, it, vi } from "vitest";

import { authority } from "../../tests/typescript/steps/pinned_peer_fixtures.ts";
// The built module: the rule is WASM the build emits beside it.
import { operatorPeerConnection } from "../dist/operator-peer.js";

const dir = mkdtempSync(join(tmpdir(), "operator-peer-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe("operator destinations", () => {
  it("refuses a name when any one of its addresses is never dialed", async () => {
    const bundle = readFileSync(authority(dir).cert, "utf8");
    const { tls } = await operatorPeerConnection("https://auth.svc.ns", { bundle });
    // No real resolver can be made to answer these two addresses.
    const system = vi.spyOn(dns, "lookup").mockImplementation(((...args: unknown[]) => {
      const callback = args.at(-1) as (error: null, addresses: object[]) => void;
      callback(null, [{ address: "10.0.0.1", family: 4 }, { address: "127.0.0.1", family: 4 }]);
    }) as unknown as typeof dns.lookup);
    const error = await new Promise<Error | null>((resolve) => tls.lookup!("auth.svc.ns", {}, (e) => resolve(e)));
    system.mockRestore();
    expect(error?.message).toContain("PEER_DESTINATION_REFUSED:");
  });

  // Forms `http::Uri` cannot hold, so no feature row can give them to both lanes.
  it.each(["https:/@auth.svc.ns", "https:/user:pw@auth.svc.ns", "https:\\\\user:pw@auth.svc.ns", "https:///user:pw@auth.svc.ns"])(
    "refuses the userinfo of %s before the call",
    async (baseUrl) => {
      const bundle = readFileSync(authority(dir).cert, "utf8");
      const { guard } = await operatorPeerConnection(baseUrl, { bundle });
      const next = vi.fn();
      await expect(guard(next)({ header: new Headers() } as never)).rejects.toThrow("INSECURE_ANCHORED_PEER:");
      expect(next).not.toHaveBeenCalled();
    },
  );
});

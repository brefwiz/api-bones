// SPDX-License-Identifier: MIT
/** The address the TypeScript lanes serve on when a caller presents a certificate. */

import assert from "node:assert/strict";
import { networkInterfaces } from "node:os";

/** An address a certificate may be presented to: loopback is never dialed. */
export function routableAddress(): string {
  const found = Object.values(networkInterfaces())
    .flatMap((addresses) => addresses ?? [])
    .find((address) => address.family === "IPv4" && !address.internal && !address.address.startsWith("169.254."));
  assert.ok(found, "the host has a routable address");
  return found.address;
}

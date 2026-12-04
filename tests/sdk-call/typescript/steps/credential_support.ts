// SPDX-License-Identifier: MIT
/**
 * What the credential object contracts of both TypeScript lanes share and that
 * imports no Cucumber: the object one scenario holds and what the server saw
 * the session it is the credential of send. The sdk-call lane's
 * `sdk_object_credential.ts` and the wasm lane's `sdk_object_wasm.ts` register
 * the steps that call these, each over its own install of the SDK.
 */

import assert from "node:assert/strict";

import type { Provider } from "./provider_process.ts";
import type { Sdk } from "./lane_support.ts";

/** Opens the SDK of the calling lane. */
type OpenSdk = (session: Parameters<typeof import("@brefwiz/api-bones-test-service-sdk").apiBonesSdk>[0], options: { baseUrl: string }) => Promise<Sdk>;

/** What a lane's world offers the credential object contracts. */
interface CredentialWorld {
  readonly provider: Provider;
}

interface Scene {
  held: ReturnType<Sdk["sessionClient"]["holdCredential"]>;
}

const scenes = new WeakMap<CredentialWorld, Scene>();

function scene(world: CredentialWorld): Scene {
  const found = scenes.get(world);
  assert.ok(found, "the caller holds the credential object");
  return found;
}

/** The credential object the scenario holds. */
export function heldCredential(world: CredentialWorld): Scene["held"] {
  return scene(world).held;
}

/** Releases the credential object the scenario holds, if it holds one. */
export function releaseCredential(world: CredentialWorld): void {
  scenes.get(world)?.held.free();
}

export async function holdCredential(world: CredentialWorld, open: OpenSdk, subject: string, org: string): Promise<void> {
  const maker = await open({ credential: "anonymous", onUnauthenticated: () => {} }, { baseUrl: world.provider.url });
  scenes.set(world, { held: maker.sessionClient.holdCredential(subject, org) });
}

export function speaksFor(world: CredentialWorld, subject: string): void {
  assert.equal(scene(world).held.subject(), subject);
}

export async function assertCarried(world: CredentialWorld, subject: string, org: string, renewals: string): Promise<void> {
  const carried = (await world.provider.seen()).map((request) => request.authorization);
  assert.deepEqual(
    carried,
    renewals.split(",").map((renewal) => `Bearer bones:${subject}:${org}:${renewal}`),
  );
}

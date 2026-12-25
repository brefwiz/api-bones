// SPDX-License-Identifier: MIT
import { vi } from "vitest";

/**
 * `@brefwiz/spiffe-client` with the Workload API watcher left for the test to
 * answer: its socket path is fixed. Everything else is the real client.
 */
export async function spiffeClientWithoutSocket() {
  const actual = await vi.importActual<Record<string, unknown>>("@brefwiz/spiffe-client");
  return { ...actual, startWatcherSafe: vi.fn() };
}

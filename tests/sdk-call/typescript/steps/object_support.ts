// SPDX-License-Identifier: MIT
/**
 * What the object contracts of both TypeScript lanes share and that imports no
 * Cucumber: the views one scenario holds, their release, the reload of
 * one, and the server script that gives a widget its kind. The sdk-call lane's
 * `sdk_object.ts` and the wasm lane's `sdk_object_wasm.ts` register the steps
 * that call these.
 */

import { context } from "@opentelemetry/api";
import type { Context } from "@opentelemetry/api";

import type { Provider } from "./provider_process.ts";
import { settle } from "./lane_support.ts";
import type { Sdk, SdkHolder, Settled } from "./lane_support.ts";

export type View = Awaited<ReturnType<Sdk["widgetsClient"]["openView"]>>;
export type Label = ReturnType<View["label"]>;

/** What a lane's world offers the object contracts. */
export interface ObjectWorld extends SdkHolder {
  readonly provider: Provider;
  refusal: unknown;
  /** The views the caller opened, in order; the caller releases or drops them. */
  views: View[];
  /** What `reload` answered, when it was not refused. */
  reloaded: View | undefined;
}

/** Releases every view the scenario still holds, so the next scenario counts only its own. */
export function releaseHeld(world: ObjectWorld): void {
  for (const view of world.views) view.free();
  world.reloaded?.free();
}

/**
 * The reload of `view`, started at once and inside `trace` when the caller is in
 * one; a refusal thrown synchronously settles like a rejected one.
 */
export function startReload(view: View, trace: Context | undefined): Promise<Settled<View>> {
  const reload = async (): Promise<View> => view.reload();
  return settle(trace === undefined ? reload() : context.with(trace, reload));
}

/** The refusal of `fn`, or `undefined` when it answered; a refusal is thrown synchronously or rejected. */
export async function refusalOf(fn: () => unknown): Promise<unknown> {
  try {
    await fn();
    return undefined;
  } catch (error) {
    return error;
  }
}

/** Scripts the server with a widget of the given name and kind. */
export async function serveWidgetOfKind(world: ObjectWorld, id: string, name: string, kind: string): Promise<void> {
  await world.provider.configure({ widgets: { [id]: name }, kinds: { [id]: kind } });
}

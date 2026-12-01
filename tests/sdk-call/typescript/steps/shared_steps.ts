// SPDX-License-Identifier: MIT
/**
 * The step handlers both TypeScript lanes share: scripting the server, walking
 * the opened list and reading the refusal the caller got. Each lane registers
 * them under its own `@cucumber/cucumber`; nothing here imports it.
 */

import assert from "node:assert/strict";

import type { Provider } from "./provider_process.ts";
import { describe, joinNumbers, numbersIn, recording } from "./lane_support.ts";
import type { Sdk } from "./lane_support.ts";

type NumbersList = ReturnType<Sdk["numbersClient"]["list"]>;
type NumbersPage = Awaited<ReturnType<NumbersList["firstPage"]>>;

/** What the shared steps read and set in a lane's world. */
export interface SharedWorld {
  readonly provider: Provider;
  caller: { subject: string; org: string; authorization: string };
  anonymous: boolean;
  list: NumbersList | undefined;
  first: NumbersPage | undefined;
  walk: AsyncIterator<NumbersPage> | undefined;
  /** Aborts the per-call signal the list was opened with. */
  abort: AbortController | undefined;
  pagesRead: number[][];
  walkOver: boolean;
  refusal: unknown;
}

export type Refusal = { code?: string; platform?: string };

/** The refusal the caller got, as the fields the steps read. */
export const refusalOf = (world: SharedWorld): Refusal => {
  assert.ok(world.refusal, "the call was refused");
  return world.refusal as Refusal;
};

/** The pages of the parts of the widget `id`, `size` to a page when the step names one. */
export const partPagesOf = (sdk: Sdk, id: string, size?: string) =>
  sdk.widgetsClient.listWidgetParts(id, size === undefined ? undefined : { pageSize: Number(size) }).pages();

/** Reads the first page of the opened list; a refusal is what the caller got. */
export async function readFirstPage(world: SharedWorld): Promise<void> {
  assert.ok(world.list && world.walk, "a Given opened the list");
  try {
    world.first = await world.list.firstPage();
  } catch (error) {
    world.refusal = error;
  }
}

/** The server process the run starts before its first scenario and stops after its last. */
export const startServer = (provider: Provider) => async () => provider.start();
export const stopServer = (provider: Provider) => async () => provider.stop();

/** The handlers of the steps the lanes answer; each lane registers them under the step text it owns. */
export const shared = {
  async widgetsServerHas(this: SharedWorld, id: string, name: string) {
    await this.provider.configure({ widgets: { [id]: name } });
  },
  async numbersServerHas(this: SharedWorld, pages: string) {
    await this.provider.configure({ pages: pages.split("|").map(numbersIn) });
  },
  async widgetHasParts(this: SharedWorld, id: string, pages: string) {
    await this.provider.configure({ parts: { [id]: pages.split("|").map((page) => page.split(",").filter((part) => part !== "")) } });
  },
  tracerDoesNotRecord() {
    recording.on = false;
  },
  signalAborted(this: SharedWorld) {
    assert.ok(this.abort, "a Given opened the list with a signal");
    this.abort.abort();
  },
  async readAfterAbortRefused(this: SharedWorld) {
    assert.ok(this.walk, "a Given opened the list");
    await assert.rejects(this.walk.next(), { code: "CANCELED" });
  },
  async nextPageOfNewWalk(this: SharedWorld) {
    assert.ok(this.list, "a Given opened the list");
    try {
      const step = await this.list.pages()[Symbol.asyncIterator]().next();
      if (step.done) this.walkOver = true;
      else this.pagesRead = [...this.pagesRead, step.value.items.map((number) => number.value)];
    } catch (error) {
      this.refusal = error;
    }
  },
  pagesReceived(this: SharedWorld, expected: string) {
    assert.equal(this.pagesRead.map(joinNumbers).join("|"), expected);
  },
  walkIsOver(this: SharedWorld) {
    assert.ok(this.walkOver, "the walk gave more after it ended");
  },
  refusalSays(this: SharedWorld, text: string) {
    assert.ok(this.refusal, "the call was refused");
    assert.ok(describe(this.refusal).includes(text), `refused with ${describe(this.refusal)}`);
  },
};

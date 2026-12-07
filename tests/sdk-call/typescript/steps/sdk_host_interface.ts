// SPDX-License-Identifier: MIT
/**
 * The TypeScript answer to `tests/sdk-call/features/sdk_host_interface.feature`
 * and `sdk_host_interface_fault.feature`: an export of the test service's
 * widgets client asks claims the steps implement, and a watch retains labels
 * they implement, through the generated wrapper alone. The faults are values the declared interface forbids, so every value
 * is handed over as the interface unchecked.
 */

import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { setTimeout as delay, setImmediate as nextTurn } from "node:timers/promises";
import { inspect } from "node:util";

import { Given, Then, When } from "@cucumber/cucumber";
import { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";
import type { WidgetClaims, WidgetLabels } from "@brefwiz/api-bones-test-service-sdk";

import { renderedSpans } from "./sdk_call.ts";
import type { SdkCallWorld } from "./sdk_call.ts";

/** The claims of one scenario and what they were asked. */
interface Kept {
  claims: unknown;
  asked: [string, bigint][];
  unasked: string[];
  /** What the claims fail with, where they were given it. */
  secret?: string;
  /** What the process wrote while an export ran. */
  output: string;
  unhandled: unknown[];
  /** What the labels answer with now. */
  label?: string;
  /** The widget of every ask of the labels. */
  labelsAsked: string[];
  /** The signal of every ask of the labels. */
  signals: AbortSignal[];
}

/** Claims of one scenario before anything is asked of them. */
const fresh = (claims: unknown, asked: [string, bigint][] = []): Kept => ({ claims, asked, unasked: [], output: "", unhandled: [], labelsAsked: [], signals: [] });

const scenarios = new WeakMap<SdkCallWorld, Kept>();

function keptBy(world: SdkCallWorld): Kept {
  const kept = scenarios.get(world);
  assert.ok(kept, "the caller keeps widget claims or watches widget labels");
  return kept;
}

/** Keeps claims whose `claim` records what it is asked and then does `answer`. */
function keep(world: SdkCallWorld, answer: () => unknown): void {
  const asked: [string, bigint][] = [];
  const claims = {
    claim(widgetId: string, atUnix: bigint): unknown {
      asked.push([widgetId, atUnix]);
      return answer();
    },
  };
  scenarios.set(world, fresh(claims, asked));
}

/** Keeps claims whose `unclaim` records what it is asked and then does `answer` with the secret they hold. */
function keepUnclaim(world: SdkCallWorld, answer: (secret: string) => unknown): void {
  const secret = `claims-secret-${randomUUID()}`;
  const claims = {
    unclaim(widgetId: string): unknown {
      kept.unasked.push(widgetId);
      return answer(secret);
    },
  };
  const kept: Kept = { ...fresh(claims), secret };
  scenarios.set(world, kept);
}

/**
 * Starts keeping what the process writes and every rejection left unhandled;
 * the function it answers stops keeping them once the turns after the call
 * have ended.
 */
function watchProcess(kept: Pick<Kept, "output" | "unhandled">): () => Promise<void> {
  const streams = [process.stdout, process.stderr];
  const writes = streams.map((stream) => stream.write);
  const record = (reason: unknown) => void kept.unhandled.push(reason);
  process.on("unhandledRejection", record);
  streams.forEach((stream, index) => {
    stream.write = ((...args: unknown[]) => {
      kept.output += String(args[0]);
      return Reflect.apply(writes[index], stream, args) as boolean;
    }) as typeof stream.write;
  });
  return async () => {
    // An unhandled rejection is reported once the turn that made it has ended.
    await nextTurn();
    await nextTurn();
    streams.forEach((stream, index) => {
      stream.write = writes[index];
    });
    process.off("unhandledRejection", record);
  };
}

const NOT_BOOLEANS: Record<string, () => unknown> = {
  "the string true": () => "true",
  "the number 1": () => 1,
  "a promise of true": () => Promise.resolve(true),
};

const UNCLAIM_FAULTS: Record<string, (secret: string) => unknown> = {
  "throws the secret": (secret) => {
    throw secret;
  },
  "returns a promise rejecting with the secret": (secret) => Promise.reject(new Error(secret)),
  "answers a promise of true": () => Promise.resolve(true),
  "answers the string true": () => "true",
  "answers the number 1": () => 1,
};

Given(/^the caller keeps widget claims that answer (true|false)$/, function (this: SdkCallWorld, answer: string) {
  keep(this, () => answer === "true");
});

Given(/^the caller keeps widget claims that answer with (the string true|the number 1|a promise of true)$/, function (this: SdkCallWorld, answer: string) {
  keep(this, NOT_BOOLEANS[answer]);
});

Given("the caller keeps widget claims that throw", function (this: SdkCallWorld) {
  keep(this, () => {
    throw new Error("the claims are broken");
  });
});

Given("the caller keeps widget claims that lack the claim member", function (this: SdkCallWorld) {
  scenarios.set(this, fresh({}));
});

Given("the caller passes null in place of the widget claims", function (this: SdkCallWorld) {
  scenarios.set(this, fresh(null));
});

Given("the caller keeps widget claims whose claim returns a rejecting promise", function (this: SdkCallWorld) {
  keep(this, () => Promise.reject(new Error("the claims are broken")));
});

Given(/^the caller keeps widget claims that answer (true|false) to an unclaim$/, function (this: SdkCallWorld, answer: string) {
  keepUnclaim(this, () => answer === "true");
});

Given("the caller keeps widget claims that cannot answer an unclaim, failing with a secret", function (this: SdkCallWorld) {
  keepUnclaim(this, (secret) => {
    throw new Error(secret);
  });
});

Given(/^the caller keeps widget claims whose unclaim (throws the secret|returns a promise rejecting with the secret|answers a promise of true|answers the string true|answers the number 1)$/, function (this: SdkCallWorld, fault: string) {
  keepUnclaim(this, UNCLAIM_FAULTS[fault]);
});

Given("the caller keeps widget claims that lack the unclaim member", function (this: SdkCallWorld) {
  scenarios.set(this, fresh({ claim: () => true }));
});

When("the caller claims the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const kept = keptBy(this);
  const sdk = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
  const unwatch = watchProcess(kept);
  try {
    this.claimed = sdk.widgetsClient.claimWidget(kept.claims as WidgetClaims, id);
  } finally {
    await unwatch();
  }
});

When("the caller unclaims the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const kept = keptBy(this);
  const sdk = await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize });
  const unwatch = watchProcess(kept);
  try {
    this.released = sdk.widgetsClient.unclaimWidget(kept.claims as WidgetClaims, id);
  } catch (error) {
    this.refusal = error;
  } finally {
    await unwatch();
  }
});

Then("the claim is released", function (this: SdkCallWorld) {
  assert.equal(this.released, true);
});

Then("the claim is not released", function (this: SdkCallWorld) {
  assert.equal(this.released, false);
});

Then("the unclaim is refused SERVICE_UNAVAILABLE with {string}", function (this: SdkCallWorld, message: string) {
  assert.equal(this.released, undefined);
  const refusal = this.refusal as { code?: string; platform?: string; message?: string } | undefined;
  assert.ok(refusal, "the unclaim was refused");
  assert.equal(refusal.code, "SERVICE_UNAVAILABLE");
  assert.equal(refusal.platform, "SERVICE_UNAVAILABLE");
  assert.equal(refusal.message, message);
});

Then("the claims were asked once to unclaim, about the widget {string}", function (this: SdkCallWorld, id: string) {
  assert.deepEqual(keptBy(this).unasked, [id]);
});

/** Every way `cause` and the causes it chains to render as text. */
function renderingsOf(cause: unknown): string[] {
  if (cause === undefined || cause === null) {
    return [];
  }
  const error = cause as { message?: string; stack?: string; cause?: unknown };
  const everything = { depth: Infinity, showHidden: true, maxStringLength: Infinity };
  return [
    String(cause),
    String(error.message),
    String(error.stack),
    String(JSON.stringify(cause)),
    inspect(cause, everything),
    ...renderingsOf(error.cause),
  ];
}

Then("the secret appears in no rendering of the refusal, no span and no process output", function (this: SdkCallWorld) {
  const { secret, output } = keptBy(this);
  assert.ok(secret, "the claims hold a secret");
  const renderings = [output, renderedSpans(), ...renderingsOf(this.refusal)];
  for (const rendering of renderings) {
    assert.ok(!rendering.includes(secret), rendering);
  }
});

Then("no rejection was left unhandled", function (this: SdkCallWorld) {
  assert.deepEqual(keptBy(this).unhandled, []);
});

Then("the widget is claimed", function (this: SdkCallWorld) {
  assert.equal(this.claimed, true);
});

Then("the widget is not claimed", function (this: SdkCallWorld) {
  assert.equal(this.claimed, false);
});

Then("the claims were asked once, about the widget {string} at {int}", function (this: SdkCallWorld, id: string, atUnix: number) {
  // The exact time arrives as a bigint: a number would not be strictly equal.
  assert.deepEqual(keptBy(this).asked, [[id, BigInt(atUnix)]]);
});

/** Labels that record what they are asked and then do `answer`, or `card` when asked for a card. */
function keepLabels(
  world: SdkCallWorld,
  answer: ((kept: Kept) => unknown) | null | undefined,
  card: ((kept: Kept, widgetId: string) => unknown) | undefined = answer ?? undefined,
): WidgetLabels {
  const kept: Kept = { ...fresh(undefined), secret: `labels-secret-${randomUUID()}` };
  // `undefined` is a host object without the member; `null` is no object.
  const labels =
    answer === null
      ? null
      : answer === undefined
        ? {}
        : {
            label(widgetId: string, signal: AbortSignal): unknown {
              kept.labelsAsked.push(widgetId);
              kept.signals.push(signal);
              return answer(kept);
            },
            card(widgetId: string, signal: AbortSignal): unknown {
              kept.labelsAsked.push(widgetId);
              kept.signals.push(signal);
              return card!(kept, widgetId);
            },
          };
  scenarios.set(world, kept);
  world.processKept = kept;
  return labels as WidgetLabels;
}

const bytesOf = (text: string | undefined): Uint8Array => new TextEncoder().encode(text);

const pending = () => new Promise<never>(() => {});

const cardOf = (kept: Kept, widgetId: string) => ({ id: widgetId, name: kept.label });

const CARD_FAULTS: Record<string, (kept: Kept) => unknown> = {
  "throws the secret": (kept) => {
    throw new Error(kept.secret);
  },
  "rejects with the secret": (kept) => Promise.reject(new Error(kept.secret)),
  "resolves to the secret": (kept) => Promise.resolve(kept.secret),
  "returns the secret as text": (kept) => kept.secret,
  "answers null": () => null,
  "answers an array": () => [],
};

Given(/^the caller watches widget labels whose card (throws the secret|rejects with the secret|resolves to the secret|returns the secret as text|answers null|answers an array)$/, async function (this: SdkCallWorld, fault: string) {
  const labels = keepLabels(this, pending, CARD_FAULTS[fault]);
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

Given("the caller watches widget labels that lack the card member", async function (this: SdkCallWorld) {
  const labels = keepLabels(this, undefined);
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

const LABEL_FAULTS: Record<string, ((kept: Kept) => unknown) | null | undefined> = {
  "widget labels whose label throws the secret": (kept) => {
    throw new Error(kept.secret);
  },
  "widget labels whose label rejects with the secret": (kept) => Promise.reject(new Error(kept.secret)),
  "widget labels whose label resolves to the secret": (kept) => Promise.resolve(kept.secret),
  "widget labels whose label returns the secret as text": (kept) => kept.secret,
  "widget labels that lack the label member": undefined,
  "null in place of the widget labels": null,
};

Given(/^the caller watches (widget labels whose label (?:throws the secret|rejects with the secret|resolves to the secret|returns the secret as text)|widget labels that lack the label member|null in place of the widget labels)$/, async function (this: SdkCallWorld, fault: string) {
  const labels = keepLabels(this, LABEL_FAULTS[fault]);
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

Given("the caller watches widget labels that answer {string} at once", async function (this: SdkCallWorld, label: string) {
  const labels = keepLabels(this, (kept) => bytesOf(kept.label), cardOf);
  keptBy(this).label = label;
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

Given("the caller watches widget labels that answer {string} after a delay", async function (this: SdkCallWorld, label: string) {
  const labels = keepLabels(this, (kept) => delay(5).then(() => bytesOf(kept.label)), (kept, id) => delay(5).then(() => cardOf(kept, id)));
  keptBy(this).label = label;
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

Given("the caller watches widget labels that cannot answer", async function (this: SdkCallWorld) {
  const labels = keepLabels(this, () => {
    throw new Error("the labels are broken");
  });
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

Given("the caller watches widget labels that stay pending", async function (this: SdkCallWorld) {
  const labels = keepLabels(this, pending);
  this.labelWatch = (await apiBonesSdk(this.session(), { baseUrl: this.provider.url, defaultPageSize: this.defaultPageSize })).widgetsClient.watchLabels(labels);
});

When("the labels now keep {string}", function (this: SdkCallWorld, label: string) {
  keptBy(this).label = label;
});

When("the caller reads the label of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const watch = this.labelWatch!;
  const unwatch = watchProcess(keptBy(this));
  this.labelRead = undefined;
  try {
    this.labelRead = await watch.read(id);
  } catch (error) {
    this.refusal = error;
  } finally {
    await unwatch();
  }
});

When("the caller reads the label of the widget {string} within {int} milliseconds through the SDK", async function (this: SdkCallWorld, id: string, millis: number) {
  const watch = this.labelWatch!;
  const unwatch = watchProcess(keptBy(this));
  this.labelRead = undefined;
  try {
    this.labelRead = await watch.readWithin(id, millis);
  } catch (error) {
    this.refusal = error;
  } finally {
    await unwatch();
  }
});

When("the caller reads the card of the widget {string} through the SDK", async function (this: SdkCallWorld, id: string) {
  const unwatch = watchProcess(this.processKept!);
  this.cardRead = undefined;
  try {
    this.cardRead = await this.labelWatch!.readCard(id);
  } catch (error) {
    this.refusal = error;
  } finally {
    await unwatch();
  }
});

Then("the card read is of the widget {string}, named {string}", function (this: SdkCallWorld, id: string, name: string) {
  assert.deepEqual([this.cardRead?.id, this.cardRead?.name], [id, name]);
});

Then("the label read is {string}", function (this: SdkCallWorld, label: string) {
  assert.deepEqual(this.labelRead, new TextEncoder().encode(label));
});

Then("the labels were asked about the widget {string} {int} time\\(s\\)", function (this: SdkCallWorld, id: string, times: number) {
  assert.deepEqual(keptBy(this).labelsAsked, Array.from({ length: times }, () => id));
});

Then("the read is refused SERVICE_UNAVAILABLE with {string}", function (this: SdkCallWorld, message: string) {
  assert.equal(this.labelRead, undefined);
  assert.equal(this.cardRead, undefined);
  const refusal = this.refusal as { code?: string; platform?: string; message?: string } | undefined;
  assert.ok(refusal, "the read was refused");
  assert.equal(refusal.code, "SERVICE_UNAVAILABLE");
  assert.equal(refusal.platform, "SERVICE_UNAVAILABLE");
  assert.equal(refusal.message, message);
});

Then("the read is refused DEADLINE_EXCEEDED", function (this: SdkCallWorld) {
  assert.equal(this.labelRead, undefined);
  const refusal = this.refusal as { connectCode?: string; message?: string } | undefined;
  assert.ok(refusal, "the read was refused");
  assert.equal(refusal.connectCode, "deadline_exceeded");
  assert.equal(refusal.message, "the labels did not answer in time");
});

Then("the labels saw their signal aborted", function (this: SdkCallWorld) {
  assert.deepEqual(keptBy(this).signals.map((signal) => signal.aborted), [true]);
});

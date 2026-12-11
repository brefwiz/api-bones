// SPDX-License-Identifier: MIT
/**
 * What both TypeScript lanes share and that imports no Cucumber: the caller's
 * context manager, the tracer registration, the settled outcome of a promise,
 * a refusal as a line of text and the opening of the SDK from the caller's
 * session. Each lane resolves its own `@cucumber/cucumber`; nothing here may.
 */

import { AsyncLocalStorage } from "node:async_hooks";

import { ROOT_CONTEXT, context, propagation, trace } from "@opentelemetry/api";
import type { Context, ContextManager, TextMapPropagator } from "@opentelemetry/api";
import { CompositePropagator, W3CBaggagePropagator, W3CTraceContextPropagator } from "@opentelemetry/core";
import { BasicTracerProvider, SamplingDecision } from "@opentelemetry/sdk-trace-base";
import type { Sampler, SpanProcessor } from "@opentelemetry/sdk-trace-base";
import type { SdkSession } from "@brefwiz/api-bones-sdk-runtime";
import type { apiBonesSdk } from "@brefwiz/api-bones-test-service-sdk";

export type Sdk = Awaited<ReturnType<typeof apiBonesSdk>>;

/** Whether the tracer records; a span that is not recording gives no traceparent. */
export const recording = { on: true };

/**
 * Registers the global tracer provider, once for the whole run, because the
 * wrapper's span sink is module-level on the global tracer.
 */
export function installTracer(spanProcessors: SpanProcessor[] = []): void {
  const sampler: Sampler = {
    shouldSample: () => ({ decision: recording.on ? SamplingDecision.RECORD_AND_SAMPLED : SamplingDecision.NOT_RECORD }),
    toString: () => "scenario-toggle",
  };
  trace.setGlobalTracerProvider(new BasicTracerProvider({ sampler, spanProcessors }));
}

/** A host context manager over async local storage that can also make a context ambient for the statements that follow. */
export class AmbientContextManager implements ContextManager {
  private readonly storage = new AsyncLocalStorage<Context>();

  active(): Context {
    return this.storage.getStore() ?? ROOT_CONTEXT;
  }

  with<A extends unknown[], F extends (...args: A) => ReturnType<F>>(ctx: Context, fn: F, thisArg?: ThisParameterType<F>, ...args: A): ReturnType<F> {
    return this.storage.run(ctx, () => fn.apply(thisArg, args));
  }

  /** Binds a function to the context; any other target is returned as it is. */
  bind<T>(ctx: Context, target: T): T {
    if (typeof target !== "function") return target;
    const manager = this;
    const bound = function (this: unknown, ...args: unknown[]): unknown {
      return manager.with(ctx, () => target.apply(this, args));
    };
    Object.defineProperty(bound, "length", { configurable: true, value: target.length });
    return bound as T;
  }

  enable(): this {
    return this;
  }

  disable(): this {
    this.storage.disable();
    return this;
  }

  enter(ctx: Context): void {
    this.storage.enterWith(ctx);
  }
}

/** The outcome of a promise that did not throw into the step. */
export type Settled<T> = { ok: true; value: T } | { ok: false; error: unknown };

export function settle<T>(promise: Promise<T>): Promise<Settled<T>> {
  return promise.then(
    (value) => ({ ok: true as const, value }),
    (error: unknown) => ({ ok: false as const, error }),
  );
}

/** A refusal as a line for an assertion message: its class, code and text. */
export const describe = (error: unknown): string =>
  error instanceof Error ? `${error.name} ${(error as { code?: string }).code ?? ""}: ${error.message}` : String(error);

export const numbersIn = (list: string): number[] => list.split(",").filter((number) => number !== "").map(Number);

export const joinNumbers = (numbers: readonly number[]): string => numbers.join(",");

/** Waits `millis`, unless the call that waits for the answer ended first. */
export function pause(millis: number, signal: AbortSignal): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (signal.aborted) {
      reject(signal.reason);
      return;
    }
    const onAbort = (): void => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, millis);
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

/** What a scenario's world offers for opening the SDK. */
export interface SdkHolder {
  opened: Sdk | undefined;
  defaultPageSize: number | undefined;
  readonly provider: { readonly url: string };
  session(): SdkSession;
}

/**
 * The SDK the scenario opened, or one opened now at the server's address from the caller's session.
 * The lane passes its own `apiBonesSdk`, so the SDK module instance stays the one the lane's steps load.
 */
export async function sdkOf(world: SdkHolder, open: typeof apiBonesSdk): Promise<Sdk> {
  world.opened ??= await open(world.session(), { baseUrl: world.provider.url, defaultPageSize: world.defaultPageSize });
  return world.opened;
}

/** Names the scenario to the server, registers the context manager and propagator a host has, and gives the scenario a recording tracer. */
export async function beginScenario(
  ambient: AmbientContextManager,
  provider: { configure(patch: { scenario: string; token: string }): Promise<void> },
  scenario: { name: string; token: string },
): Promise<void> {
  await provider.configure({ scenario: scenario.name, token: scenario.token });
  context.setGlobalContextManager(ambient.enable());
  propagation.setGlobalPropagator(new CompositePropagator({ propagators: [new W3CTraceContextPropagator(), new W3CBaggagePropagator()] }));
  recording.on = true;
}

/** Registers a host propagator that writes `text` verbatim as the caller's `baggage`, beside the trace context one. */
export function carryBaggage(text: string): void {
  const verbatim: TextMapPropagator = {
    inject: (_context, carrier, setter) => setter.set(carrier, "baggage", text),
    extract: (held) => held,
    fields: () => ["baggage"],
  };
  propagation.disable();
  propagation.setGlobalPropagator(new CompositePropagator({ propagators: [new W3CTraceContextPropagator(), verbatim] }));
}

/** Registers a host propagator that writes the trace context and no `baggage`. */
export function carryNoBaggage(): void {
  propagation.disable();
  propagation.setGlobalPropagator(new W3CTraceContextPropagator());
}

/** Resets the server's record of the scenario and unregisters what the scenario's host registered. */
export async function endScenario(provider: { reset(): Promise<void> }): Promise<void> {
  await provider.reset();
  recording.on = true;
  context.disable();
  propagation.disable();
}

export type CatalogPackage = typeof import("@brefwiz/api-bones-test-service-sdk");
export type Rendered = { text: string; hint?: string };

/** What one scenario holds of the error-catalog contracts. */
export interface CatalogsHeld {
  /** Whether "renders in" loads the locale first: the rendering contract does, the loading contract judges loading itself. */
  autoLoad: boolean;
  /** The refusal of the last rendering step, when it was refused. */
  rendering: { ok: true; value: Rendered } | { ok: false; error: unknown } | undefined;
  /** What the last load step answered. */
  loaded: { ok: true } | { ok: false; error: unknown } | undefined;
  /** A load a step started and left for the next one to join. */
  pending?: Promise<Settled<unknown>>;
}

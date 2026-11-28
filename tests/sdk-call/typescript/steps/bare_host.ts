// SPDX-License-Identifier: MIT
/**
 * Loaded before the SDK in the bare-host profile: takes the api-bones exchange
 * slot with a value that is no exchange, so the runtime's install finds the
 * slot defined and leaves it, and the wasm core finds no function in it.
 */
Object.defineProperty(globalThis, Symbol.for("brefwiz.api-bones.node-exchange"), {
  value: undefined,
  writable: false,
  configurable: false,
  enumerable: false,
});

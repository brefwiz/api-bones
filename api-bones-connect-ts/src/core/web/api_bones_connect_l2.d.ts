// SPDX-License-Identifier: MIT
// The part of the wasm-bindgen module `scripts/build-core-wasm.mjs` emits into
// `dist/core` that this package's sources call.
export default function init(options?: { module_or_path: Uint8Array }): Promise<unknown>;

export const api_bones__public_write: {
  api_bones__public_write__public_write_key(input: Uint8Array): Uint8Array;
  api_bones__public_write__public_write_policy(input: Uint8Array): Uint8Array;
  api_bones__public_write__public_write_proof(input: Uint8Array): Uint8Array;
  api_bones__public_write__public_write_proof_demand(input: Uint8Array): Uint8Array;
};

// SPDX-License-Identifier: MIT
// The part of the wasm-bindgen module `scripts/build-core-wasm.mjs` emits into
// `dist/operator-core` that this package calls.

export function initSync(input: { module: Uint8Array }): unknown;
export function check_operator_url(url: string): string | undefined;
export function check_operator_server_id(serverId: string): string | undefined;
export function check_operator_address(address: string): string | undefined;
export function check_operator_headers(names: string[]): string | undefined;

export class OperatorAnchor {
  constructor(pem: string);
  live_pem(): string;
  judge(
    chain: Uint8Array[],
    host: string,
    serverId: string | undefined,
    verify: (hash: string | null, pss: boolean, spki: Uint8Array, message: Uint8Array, signature: Uint8Array) => boolean,
  ): string | undefined;
}

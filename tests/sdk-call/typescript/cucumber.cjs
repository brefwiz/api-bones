// SPDX-License-Identifier: MIT
// The sdk-call contract lives beside this lane, at ../features. The Rust lane
// answers the same file; the wasm-load, package-values, node-transport and list-abort contracts are this lane's alone. This lane
// drives the generated wrapper of the test service over its wasm Layer 2 and
// nothing else.
module.exports = {
  default: {
    paths: [
      "../features/sdk_call.feature",
      "../features/sdk_wasm_load.feature",
      "../features/sdk_package_values.feature",
      "../features/sdk_node_transport.feature",
      "../features/sdk_list_abort.feature",
    ],
    import: ["steps/sdk_call.ts", "steps/sdk_wasm_load.ts", "steps/sdk_package_values.ts", "steps/sdk_node_transport.ts"],
    strict: true,
    // The summary formatter on stderr prints each failing scenario and its
    // assertion after the progress dots, which the streamed log otherwise cuts.
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
  // The installed exchange is permanent for the life of the process, so a host
  // without one is a process that starts without one: bare_host.ts takes the
  // slot before the SDK loads and leaves it holding no exchange.
  bare_host: {
    paths: ["../features/sdk_node_bare_host.feature"],
    import: ["steps/bare_host.ts", "steps/sdk_call.ts", "steps/sdk_wasm_load.ts", "steps/sdk_package_values.ts", "steps/sdk_node_transport.ts"],
    strict: true,
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
};

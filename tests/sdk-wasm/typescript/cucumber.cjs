// SPDX-License-Identifier: MIT
// The wasm-load, package-values, node-transport, node-bare-host, list-abort and
// object-wasm contracts live beside this project, at ../features, and are the
// TypeScript face's alone. The sdk-call, object and error-catalog contracts
// have their own steps in tests/sdk-call/typescript. These contracts drive the generated
// wrapper of the test service over its wasm Layer 2 and nothing else.
module.exports = {
  default: {
    paths: [
      "../features/sdk_wasm_load.feature",
      "../features/sdk_package_values.feature",
      "../features/sdk_node_transport.feature",
      "../features/sdk_list_abort.feature",
      "../features/sdk_object_wasm.feature",
    ],
    import: ["steps/sdk_call.ts", "steps/sdk_wasm_load.ts", "steps/sdk_package_values.ts", "steps/sdk_node_transport.ts", "steps/sdk_object_wasm.ts"],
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

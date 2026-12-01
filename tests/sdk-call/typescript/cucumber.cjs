// SPDX-License-Identifier: MIT
// The sdk-call contract lives beside this lane, at ../features. The Rust lane
// and the generated dispatch of this directory (ci-e2e-typescript-lane) answer
// the same file; this project is its hand-written Cucumber face, together with the object,
// error-catalog, fleet-identity and host-capability contracts shared with the
// other languages. The wasm-load, package-values, node-transport, node-bare-host,
// list-abort and object-wasm contracts belong to ../../sdk-wasm/typescript. These steps drive
// the generated wrapper of the test service over its wasm Layer 2 and nothing
// else.
module.exports = {
  default: {
    paths: [
      "../features/sdk_call.feature",
      "../features/sdk_object.feature",
      "../features/sdk_object_release.feature",
      "../features/sdk_error_catalogs.feature",
      "../features/sdk_error_catalogs_loading.feature",
      "../features/sdk_fleet_identity.feature",
      "../features/sdk_host_capability.feature",
    ],
    import: ["steps/sdk_call.ts", "steps/sdk_object.ts", "steps/sdk_error_catalogs.ts", "steps/sdk_fleet_identity.ts", "steps/sdk_host_capability.ts"],
    strict: true,
    // The summary formatter on stderr prints each failing scenario and its
    // assertion after the progress dots, which the streamed log otherwise cuts.
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
};

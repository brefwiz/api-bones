// SPDX-License-Identifier: MIT
// The sdk-call contract lives beside this lane, at ../features. The Rust lane
// and the generated dispatch of this directory (ci-e2e-typescript-lane) answer
// the same file; this project is its hand-written Cucumber face, together with
// the object, credential-object, credential-peers, client-module, error-catalog, error-violation, plan-refusal, typed-error,
// fleet-identity, host-capability, host-navigation, npm-bin, peer-opener, static-object, locale, source-refusal and host-interface contracts shared with the other languages
// (the host-interface and locale faults and the Postgres contract are this
// lane's alone). The wasm-load,
// package-values, node-transport, node-bare-host, list-abort and object-wasm
// contracts belong to ../../sdk-wasm/typescript. These steps drive the
// generated wrapper of the test service over its wasm Layer 2 and nothing else.
module.exports = {
  default: {
    paths: [
      "../features/sdk_call.feature",
      "../features/sdk_client_constructor.feature",
      "../features/sdk_client_constructor_fault.feature",
      "../features/sdk_client_identity.feature",
      "../features/sdk_client_identity_fault.feature",
      "../features/sdk_client_module.feature",
      "../features/sdk_cookie_jar.feature",
      "../features/sdk_credential_peers.feature",
      "../features/sdk_npm_bin.feature",
      "../features/sdk_object.feature",
      "../features/sdk_peer_opener.feature",
      "../features/sdk_peer_refusal.feature",
      "../features/sdk_opener_size.feature",
      "../features/sdk_object_credential.feature",
      "../features/sdk_object_hold.feature",
      "../features/sdk_object_release.feature",
      "../features/sdk_error_catalogs.feature",
      "../features/sdk_error_catalogs_loading.feature",
      "../features/sdk_error_violations.feature",
      "../features/sdk_plan_refusal.feature",
      "../features/sdk_enum_names.feature",
      "../features/sdk_list_collect.feature",
      "../features/sdk_client_header.feature",
      "../features/sdk_locale.feature",
      "../features/sdk_locale_fault.feature",
      "../features/sdk_source_refusal.feature",
      "../features/sdk_root_members.feature",
      "../features/sdk_static_object.feature",
      "../features/sdk_object_property.feature",
      "../features/sdk_call_env.feature",
      "../features/sdk_typed_errors.feature",
      "../features/sdk_fleet_identity.feature",
      "../features/sdk_host_capability.feature",
      "../features/sdk_host_navigation.feature",
      "../features/sdk_runtime_sql.feature",
      "../features/sdk_host_interface.feature",
      "../features/sdk_host_interface_fault.feature",
    ],
    import: ["steps/sdk_call.ts", "steps/sdk_client_constructor.ts", "steps/sdk_client_constructor_fault.ts", "steps/sdk_client_identity.ts", "steps/sdk_client_module.ts", "steps/sdk_cookie_jar.ts", "steps/sdk_credential_peers.ts", "steps/sdk_npm_bin.ts", "steps/sdk_root_members.ts", "steps/sdk_object.ts", "steps/sdk_peer_opener.ts", "steps/sdk_peer_refusal.ts", "steps/sdk_static_object.ts", "steps/sdk_object_property.ts", "steps/sdk_call_env.ts", "steps/sdk_object_credential.ts", "steps/sdk_error_catalogs.ts", "steps/sdk_error_violations.ts", "steps/sdk_plan_refusal.ts", "steps/sdk_list_collect.ts", "steps/sdk_locale.ts", "steps/sdk_source_refusal.ts", "steps/sdk_client_header.ts", "steps/sdk_typed_errors.ts", "steps/sdk_fleet_identity.ts", "steps/sdk_host_capability.ts", "steps/sdk_host_navigation.ts", "steps/sdk_host_interface.ts", "steps/sdk_runtime_sql.ts"],
    strict: true,
    // The summary formatter on stderr prints each failing scenario and its
    // assertion after the progress dots, which the streamed log otherwise cuts.
    format: ["progress", "summary:/dev/stderr"],
    publishQuiet: true,
  },
};

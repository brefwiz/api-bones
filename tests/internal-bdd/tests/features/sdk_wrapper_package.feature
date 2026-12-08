# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A Layer 2 crate generates the wrapper of the package its manifest names

  The TypeScript wrapper of a Layer 2 crate is the package named by the
  `package.json` tracked in its output directory: one crate, one wrapper, one
  package. A service whose crates are published as different packages gets one
  wrapper per package. Generation is refused when the tracked manifest is
  missing or untracked, when no SDK surface lists its package as a TypeScript
  target, when a surface that lists it names an endpoint the crate does not
  serve, when the crate links another crate's wasm exports, and when the
  output directory tracks an `api-surface.d.ts` or a `src/` file the generator
  did not write. An export of a surface that does not list the package belongs
  to another package and is left out of the snapshot.
  The members of a oneof an args message declares are one parameter, named by
  the oneof in lower camel case, in the `{ case, value }` shape of
  protobuf-es. Generation is refused when protobuf-es respells the oneof's or
  a member's name, and when the arguments message of a host interface method or
  a client's options message declares a oneof.

  The `l2-methods.json` it writes resolves the endpoints of a Rust method per
  surface: one name on Types of different surfaces resolves to each surface's
  own endpoints. Two Types of one surface that export the same name are told
  apart by `Type.method` entries; a bare entry naming both is refused, and a
  name no entry lists, such as a sync method, needs no qualification. Their
  TypeScript options types are named with their Type. A tracked snapshot of
  another schema, or missing a field, is refused rather than replaced.

  The `package.json` the generator writes derives its registry access and its
  published files from the package: a published crate whose license is
  OSI-approved publishes with `public` access, any other license publishes
  `restricted`, and the files are the directories the exports reach.

  An export marked `#[export(test_only)]` behind one `#[cfg(feature = "...")]`
  is gated: no published source of the package names it, and `build-ts` writes
  it only to a `test-only/` entry that no `files` or `exports` entry reaches. A
  published artefact or a native binding that names a gated export fails the
  generation. The TypeScript test lane drives the test-only entry and calls
  the gated exports of the surfaces the package lists, and refuses one on a
  surface with no published export. A feature condition on an unmarked export is refused.

  A client's options carry no transport trust and never name the server: the
  TypeScript wrapper refuses an options message with a field that is trust or
  an address, however deeply the message nests it. The `wrapper package`
  subcommand prints the one package the SPEC lists for a native language and
  refuses none or more than one. `--bindings` belongs to the native wrappers;
  the TypeScript wrapper refuses it.

  @state:happy
  Scenario: Two crates published as two packages generate one wrapper each
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "beta" published as "@acme/beta"
    When the wrapper is generated for every crate
    Then every generation succeeded
    And the wrapper of the crate "alpha" is the package "@acme/alpha"
    And the wrapper of the crate "beta" is the package "@acme/beta"

  @state:happy
  Scenario: An export that takes its arguments message whole has one parameter per field
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "echo_fields" taking the eight-field message "EightFields" whole
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "export function echoFields(name: string, quantity: number, active: boolean, ratio: number, offset: bigint, note: string, limit: number, serial: bigint): EightFields"

  @state:happy
  Scenario: The members of a declared oneof are one parameter in the case and value shape
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "echo_fields" taking the eight-field message "EightFields" whole
    And the message the crate "alpha" takes whole declares the fields "limit" through "serial" as the oneof "grant_target"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares 'export function echoFields(name: string, quantity: number, active: boolean, ratio: number, offset: bigint, note: string, grantTarget: { readonly case: "limit"; readonly value: number } | { readonly case: "serial"; readonly value: bigint }): EightFields'

  @state:error
  Scenario: A oneof whose name protobuf-es respells is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "echo_fields" taking the eight-field message "EightFields" whole
    And the message the crate "alpha" takes whole declares the fields "limit" through "serial" as the oneof "to_string"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "protobuf-es respells the name `toString`"

  @state:error
  Scenario: A host interface whose method arguments declare a oneof is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" takes a host interface whose method arguments declare the oneof "proof"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "declares the oneof `proof`, which a host interface cannot spell"

  @state:error
  Scenario: A host interface method answering another error type is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" takes a host interface whose method answers the error "Other"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "returns `bool`, `Result<bool, HostUnavailable>`, `HostBytes<'_>` or `HostMessage<'_, M>` of a generated message"

  @state:error
  Scenario: A retained host interface without MaybeSend and MaybeSync is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" retains a host interface without MaybeSend and MaybeSync
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a retained host interface declares `MaybeSend + MaybeSync`"

  @state:error
  Scenario: A TypeScript client options message that declares a oneof is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the client options of the crate "alpha" declare the oneof "scope"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "declare the oneof `acme.v1.ClientOptions.scope`, which options cannot spell"

  @state:error
  Scenario: A crate whose package no surface lists is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "beta" published as "@acme/beta"
    And the SPEC lists only the package "@acme/alpha"
    When the wrapper is generated for the crate "beta"
    Then the generation is refused with "no sdk_surfaces entry lists `@acme/beta` as a typescript target package"

  @state:error
  Scenario: An output directory without a tracked package.json is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the package.json of the crate "alpha" is not tracked by git
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "is not tracked by git: the wrapper package is the name in the tracked package.json"

  @state:error
  Scenario: An output directory without a package.json is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has no package.json
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the wrapper package is the name in the tracked package.json"

  @state:happy
  Scenario: An export of a surface that does not list the package is left out
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the SPEC moves the surface "s-alpha" to the package "@acme/elsewhere"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the snapshot of the crate "alpha" has no method of the surface "s-alpha"

  @state:happy
  Scenario: A test_only export is left out of the published package
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the test_only export "seed_state"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "label()"
    And no published source of the crate "alpha" names "seed_state"
    And no published source of the crate "alpha" names "seedState"

  @state:happy
  Scenario: The built package ships a test_only export in its test-only entry alone
    Given the built wrapper of the test service
    Then no file the package publishes names "seeded_page_size"
    And no file the package publishes names "seededPageSize"
    And the test-only entry of the package names "seededPageSize"
    And the npm tarball of the package holds no test-only file

  @state:error
  Scenario: A feature condition on an unmarked export is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "seed_state" under the condition 'feature = "seed"'
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "use sdk-* gating, or mark it test_only"

  @state:error
  Scenario Outline: Published bindings that name a test_only export are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the test_only export "seed_state"
    When the "<language>" wrapper of the crate "alpha" is generated over leaked bindings
    Then the generation is refused with "declares `ALPHAClient::seed_state`"
    And the refusal names "leaked.<file>"

    Examples:
      | language | file  |
      | kotlin   | kt    |
      | swift    | swift |

  @state:error
  Scenario: A surface that lists the package and names an endpoint the crate does not serve is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the surface "s-alpha" names the endpoint "acme.v1.Alpha/Unserved"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "surface `s-alpha` lists package `@acme/alpha` and names endpoint `acme.v1.Alpha/Unserved`, which no export of `alpha` serves"

  @state:error
  Scenario: A crate that enables another crate's wasm exports is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" enables the wasm feature of the crate "beta"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "feature `wasm` of `alpha` enables `beta/wasm`: a wrapper links no other crate's wasm exports"

  @state:happy
  Scenario: One method name on Types of different surfaces resolves to each surface's endpoints
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "authorize" on the Type "Device" of the surface "s-device"
    And the crate "alpha" exports "authorize" on the Type "Flow" of the surface "s-flow"
    And the surface "s-device" serves the endpoint "acme.v1.Device/Authorize" through "authorize"
    And the surface "s-flow" serves the endpoint "acme.v1.Flow/Authorize" through "authorize"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the snapshot of the crate "alpha" has "authorize" on the Type "Device" serving only "acme.v1.Device/Authorize"
    And the snapshot of the crate "alpha" has "authorize" on the Type "Flow" serving only "acme.v1.Flow/Authorize"

  @state:happy
  Scenario: Qualified names resolve one method name per Type of one surface
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "admit" on the Type "Guard" of the surface "s-guard"
    And the crate "alpha" exports "admit" on the Type "Verified" of the surface "s-guard"
    And the surface "s-guard" serves the endpoint "acme.v1.Guard/Admit" through "Guard.admit"
    And the surface "s-guard" serves the endpoint "acme.v1.Verified/Admit" through "Verified.admit"
    And the generator is prepared for the crate "alpha"
    When the prepared generator runs
    Then every generation succeeded
    And the snapshot of the crate "alpha" has "admit" on the Type "Guard" serving only "acme.v1.Guard/Admit"
    And the snapshot of the crate "alpha" has "admit" on the Type "Verified" serving only "acme.v1.Verified/Admit"

  @state:happy
  Scenario: Options types of one method name on two Types are named with their Type
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "admit" with an optional argument on the Type "Guard" of the surface "s-guard"
    And the crate "alpha" exports "admit" with an optional argument on the Type "Verified" of the surface "s-guard"
    And the surface "s-guard" serves the endpoint "acme.v1.Guard/Admit" through "Guard.admit"
    And the surface "s-guard" serves the endpoint "acme.v1.Verified/Admit" through "Verified.admit"
    And the generator is prepared for the crate "alpha"
    When the prepared generator runs
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "export type GuardAdmitOptions = CallOptions & {"
    And the TypeScript client of the crate "alpha" declares "export type VerifiedAdmitOptions = CallOptions & {"

  @state:happy
  Scenario: One sync method name on two Types of one surface needs no qualification
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports the sync "ready" on the Type "RoleFactsReplica" of the surface "s-replica"
    And the crate "alpha" exports the sync "ready" on the Type "RelayConsentReplica" of the surface "s-replica"
    And the generator is prepared for the crate "alpha"
    When the prepared generator runs
    Then every generation succeeded
    And the snapshot of the crate "alpha" has "ready" on the Type "RoleFactsReplica" serving no endpoint
    And the snapshot of the crate "alpha" has "ready" on the Type "RelayConsentReplica" serving no endpoint

  @state:error
  Scenario: A bare method name two Types of one surface export is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "admit" on the Type "Guard" of the surface "s-guard"
    And the crate "alpha" exports "admit" on the Type "Verified" of the surface "s-guard"
    And the surface "s-guard" serves the endpoint "acme.v1.Guard/Admit" through "admit"
    And the generator is prepared for the crate "alpha"
    When the prepared generator runs
    Then the generation is refused with "write `Type.method` (`Guard.admit`, `Verified.admit`)"

  @state:error
  Scenario: An endpoint a surface names is served only by an export of that surface
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports "authorize" on the Type "Flow" of the surface "s-beta"
    And the surface "s-beta" serves the endpoint "acme.v1.Beta/Authorize" through "authorize"
    And the surface "s-alpha" serves the endpoint "acme.v1.Alpha/Authorize" through "authorize"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "surface `s-alpha` lists package `@acme/alpha` and names endpoint `acme.v1.Alpha/Authorize`, which no export of `alpha` serves"

  @state:error
  Scenario: A tracked snapshot of another schema is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" tracks an l2-methods.json of the schema "api-bones.l2-methods/v0"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "snapshot schema is `api-bones.l2-methods/v0`, expected `api-bones.l2-methods/v1`"

  @state:error
  Scenario: A tracked snapshot missing a field is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" tracks an l2-methods.json without the field "kind"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "missing field `kind`"

  @state:error
  Scenario: An output directory that tracks hand-written source is refused, each file named
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the output of the crate "alpha" tracks the hand-written file "api-surface.d.ts"
    And the output of the crate "alpha" tracks the hand-written file "src/index.ts"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "tracks files the generator does not own"
    And the refusal names "api-surface.d.ts"
    And the refusal names "src/index.ts"
    And the refusal does not name "package.json"

  @state:happy
  Scenario: An output directory that tracks a generated snapshot is regenerated
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the output of the crate "alpha" tracks the generated file "api-surface.d.ts"
    When the wrapper is generated for every crate
    Then every generation succeeded
    And the wrapper of the crate "alpha" is the package "@acme/alpha"

  @state:happy
  Scenario: An Apache-2.0 package publishes public and ships its dist directory
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" is licensed "Apache-2.0" and publishes to a registry
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the manifest of the crate "alpha" publishes with the access "public"
    And the manifest of the crate "alpha" ships exactly "dist"

  @state:happy
  Scenario Outline: A package under a license that is not OSI-approved publishes restricted
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" is licensed "<license>" and publishes to a registry
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the manifest of the crate "alpha" publishes with the access "restricted"
    And the manifest of the crate "alpha" ships exactly "dist"

    Examples:
      | license                |
      | Elastic-2.0            |
      | LicenseRef-Proprietary |

  @state:error
  Scenario Outline: A client whose options carry trust or an address is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the client options of the crate "alpha" declare the field "<field>"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "<reason>"

    Examples:
      | field      | reason                    |
      | tls_mode   | names transport trust     |
      | server_url | names the server's address |

  @state:error
  Scenario: A client whose options nest a certificate authority is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the client options of the crate "alpha" nest a message with the field "ca_pem"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "names transport trust"
    And the refusal names "ca_pem"

  @state:happy
  Scenario: A client whose options carry only call tuning generates
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the client options of the crate "alpha" declare the field "page_size"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded

  @state:happy
  Scenario: The package subcommand prints the one package a language lists
    Given a SPEC listing the Kotlin package "@acme/alpha-kotlin"
    When the package of the language "kotlin" is printed
    Then the package printed is "@acme/alpha-kotlin"

  @state:error
  Scenario: The package subcommand refuses a language no surface lists
    Given a SPEC listing the Kotlin package "@acme/alpha-kotlin"
    When the package of the language "swift" is printed
    Then the generation is refused with "no sdk_surfaces entry lists a swift target package"

  @state:error
  Scenario: The package subcommand refuses a language listing two packages
    Given a SPEC listing the Kotlin package "@acme/alpha-kotlin"
    And the SPEC also lists the Kotlin package "@acme/beta-kotlin"
    When the package of the language "kotlin" is printed
    Then the generation is refused with "more than one kotlin package"

  @state:error
  Scenario: The TypeScript wrapper refuses a bindings directory
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the generator is given the bindings directory "uniffi-out"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "--bindings is the uniffi output of the Kotlin, Swift, Pigeon and Python wrappers"

  @state:error
  Scenario: A crate locking unsupported SDK macros is refused by name
    Given a Layer 2 crate that locks api-bones-sdk-macros "0.13.0"
    When the features of that crate are checked
    Then the generation is refused with "unsupported api-bones-sdk-macros 0.13.0"
    And the refusal names the macros range of this checkout

  @state:happy
  Scenario: A crate locking the supported SDK macros through a dependency passes the check
    Given a Layer 2 crate that locks the supported api-bones-sdk-macros through a dependency
    When the features of that crate are checked
    Then every generation succeeded

  @state:error
  Scenario: A crate without a lockfile is refused naming the lockfile
    Given a Layer 2 crate that has no Cargo.lock
    When the features of that crate are checked
    Then the generation is refused with "needs an up-to-date Cargo.lock"

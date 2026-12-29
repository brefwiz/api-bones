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

  A crate whose source names a SQL item of `api_bones_transport::host` gets
  `pg` as an optional peer of its package, with the range the runtime
  declares; any other crate's package names no `pg`.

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
  it only to a `test-only/` entry that no `files` or `exports` entry reaches;
  `build-ts --published-only` writes no such entry. A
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

  @state:happy
  Scenario: A parameter named after a reserved word is spelled with a trailing underscore
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message JoinArgs { string class = 1; }
      """
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(sync)]
          pub fn join(class: String) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "export function join(class_: string): string"

  @state:happy
  Scenario: A crate that names a host SQL item declares pg as an optional peer
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      use api_bones_transport::host::sql_connect;

      #[client(surface = "s-alpha")]
      impl ALPHAClient {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the manifest of the crate "alpha" declares the optional peer "pg" with the range its runtime declares

  @state:happy
  Scenario: A client opened over a shared client is a static of its class and publishes no share
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", shared)]
      impl Sessions {
          #[export(sync)]
          pub fn ready(&self) -> bool { body() }
      }
      #[client(surface = "s-alpha")]
      impl Grants {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
          #[export(sync, constructor, ffi = false)]
          pub fn over_sessions(sessions: &Sessions) -> Self { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "static overSessions(sessions: Sessions): Grants"
    And neither the entry nor the surface of the crate "alpha" names "__api_bones_sdk_share"

  @state:error
  Scenario: A shared client that no constructor takes is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", shared)]
      impl Sessions {
          #[export(sync)]
          pub fn ready(&self) -> bool { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`Sessions` is `shared` and no `#[export(constructor)]` takes it: drop `shared`"

  @state:error
  Scenario: A constructor over a client that is not shared is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Sessions {
          #[export(sync)]
          pub fn ready(&self) -> bool { body() }
      }
      #[client(surface = "s-alpha")]
      impl Grants {
          #[export(sync, constructor, ffi = false)]
          pub fn over_sessions(sessions: &Sessions) -> Self { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "constructor `over_sessions` of `Grants` takes `&Sessions`, which is not a `#[client(.., shared)]` instance client of the crate"

  @state:happy
  Scenario: A crate that names no host SQL item declares no pg peer
    Given a service with the crate "alpha" published as "@acme/alpha"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the manifest of the crate "alpha" names no peer "pg"

  @state:happy
  Scenario: A sync export with one optional argument and no answer takes its options alone
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" exports the sync "forget" with an optional argument on the Type "ALPHAClient" of the surface "s-alpha"
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the TypeScript client of the crate "alpha" declares "forget(opts?: ForgetOptions): void"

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

  @state:happy
  Scenario: A published-only build writes no test-only entry
    Given the built wrapper of the test service
    When the test service wrapper is built with "--published-only" into an empty package
    Then every generation succeeded
    And that package is built and holds no test-only entry

  @state:happy
  Scenario: A crate that declares no crate-type is built into its package
    Given the test service crate "tests/l2-opener", whose manifest declares no crate-type
    When the wrapper of "tests/l2-opener" is built into an empty copy of "api-bones-test-service-opener-ts"
    Then every generation succeeded
    And that package holds the built module "api_bones_test_service_opener_bg.wasm"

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

  @state:error
  Scenario: An object and a message of one name are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct Empty;
      #[client(object, surface = "s-alpha")]
      impl Empty {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[client(surface = "s-alpha")]
      impl Device {
          #[export]
          pub async fn make(&self) -> Result<generated::acme::v1::Empty, Error> { body() }
      }
      """
    And the surface "s-alpha" serves the endpoint "acme.v1.Device/Make" through "make"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`acme.v1.Empty` and the exported object `Empty` are both named `Empty`"

  @state:error
  Scenario: An object property that holds no object type is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct Holder {
          pub held: Other,
      }
      #[client(object, surface = "s-alpha")]
      impl Holder {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the `pub` field `held` of `Holder`: both it and `Other` are `#[client(object)]` types"

  @state:error
  Scenario: An object property that is not a bare name is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct Holder {
          pub held: Vec<Other>,
      }
      #[client(object, surface = "s-alpha")]
      impl Holder {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `pub` field of a `#[client(object)]` type is named and holds"

  @state:error
  Scenario Outline: A native wrapper refuses an object property
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct Holder {
          pub held: Other,
      }
      #[client(object)]
      pub struct Other;
      #[client(object, surface = "s-alpha")]
      impl Holder {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[client(object, surface = "s-alpha")]
      impl Other {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      """
    When the "<language>" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "object property held of `Holder`: the <name> wrapper does not generate a property"

    Examples:
      | language | name   |
      | kotlin   | Kotlin |
      | swift    | Swift  |

  @state:error
  Scenario: A CallEnv outside the last parameter of a sync function is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(sync)]
          pub fn here(env: CallEnv, id: String) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `CallEnv` is taken by value, as the last parameter of an export with no receiver"

  @state:error
  Scenario Outline: A native wrapper refuses a CallEnv parameter
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      pub mod tools {
          #[export(sync)]
          pub fn here(env: CallEnv) -> String { body() }
      }
      """
    When the "<language>" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "`CallEnv` parameter of here: the <name> wrapper has no env to pass it"

    Examples:
      | language | name   |
      | kotlin   | Kotlin |
      | swift    | Swift  |

  @state:error
  Scenario: Root members off a module are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", root)]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`root` goes on a `#[client]` module"

  @state:error
  Scenario: An async root member is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", root)]
      pub mod tools {
          #[export]
          pub async fn ping() -> Result<generated::acme::v1::Empty, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`root`: `ping` is async, and a member of the entry's result is `sync`"

  @state:error
  Scenario: Root members in a crate with no entry are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", root)]
      pub mod tools {
          #[export(sync)]
          pub fn ping() -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`root` on `tools`: the crate has no instance `#[client]`, so no entry"

  @state:error
  Scenario: Root members in a package that carries no instance client are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(surface = "other-alpha", root)]
      pub mod tools {
          #[export(sync)]
          pub fn ping() -> String { body() }
      }
      """
    And the SPEC moves the surface "s-alpha" to the package "@acme/elsewhere"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`root`: the crate has no instance `#[client]`, so no entry"

  @state:error
  Scenario: A contract error code that spells no identifier is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      enum AcmeError {
        ACME_ERROR_UNSPECIFIED = 0;
        ACME_ERROR_2FA = 1;
      }
      service Alpha {
        rpc Verify(Empty) returns (Empty) {
          option (bones.v1.errors) = "2FA";
        }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`AcmeError`: code `2FA` spells no identifier"

  @state:error
  Scenario: A root member under a name the entry's result holds is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", root)]
      pub mod tools {
          #[export(sync)]
          pub fn device() -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the root member `device` is `device`, which `AcmeSdk` already holds"

  @state:error
  Scenario Outline: A native wrapper refuses root members
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", root)]
      pub mod tools {
          #[export(sync)]
          pub fn ping() -> String { body() }
      }
      """
    When the "<language>" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "root member ping: the <name> wrapper has no generated entry to hold it"

    Examples:
      | language | name   |
      | kotlin   | Kotlin |
      | swift    | Swift  |

  @state:error
  Scenario: An opener that is not an async module function is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(sync, opens = peer_sdk)]
          pub fn session_client() -> Session { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`opens` goes on a free `async fn` of a `#[client]` module"

  @state:error
  Scenario: An opener that names a path is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer::sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`opens` names a crate, not a path"

  @state:error
  Scenario: An opener that answers no credential object is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`opens` on `session_client`: it answers a `#[client(object, credential)]` type of this crate"

  @state:error
  Scenario: An opener whose credential tells no base URL is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`Session` has no `#[export(sync)] fn base_url(&self) -> String`"

  @state:error
  Scenario: A peer crate no surface lists is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "no sdk_surfaces entry lists the crate for rust"

  @state:error
  Scenario: A peer crate outside the workspace is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the workspace has no crate of that name"

  @state:error
  Scenario: A peer package no tracked manifest names is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the service directory is a git repository
    And the workspace of the crate "alpha" holds the peer crate "peer-sdk"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "0 tracked package.json files are named `@acme/peer`, not one"

  @state:error
  Scenario: Two peers opened by one crate are refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the contract of the crate "alpha" also declares
      """
      message OtherClientArgs { string origin = 1; }
      """
    And the service directory is a git repository
    And the workspace of the crate "alpha" holds the peer crate "peer-sdk"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the service repository tracks the package.json of the peer "@acme/peer" at "peers/peer-sdk"
    And the workspace of the crate "alpha" holds the peer crate "other-sdk"
    And the SPEC lists the peer crate "other-sdk" for the TypeScript package "@acme/other"
    And the service repository tracks the package.json of the peer "@acme/other" at "peers/other-sdk"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
          #[export(opens = other_sdk)]
          pub async fn other_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    And the surface "s-alpha" serves the endpoint "acme.v1.Fixtures/SessionClient" through "session_client"
    And the surface "s-alpha" serves the endpoint "acme.v1.Fixtures/OtherClient" through "other_client"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`opens` names more than one peer SDK: other_sdk, peer_sdk"

  @state:error
  Scenario: A peer opened by a crate with its own entry is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the service directory is a git repository
    And the workspace of the crate "alpha" holds the peer crate "peer-sdk"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the service repository tracks the package.json of the peer "@acme/peer" at "peers/peer-sdk"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    And the surface "s-alpha" serves the endpoint "acme.v1.Fixtures/SessionClient" through "session_client"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`opens`: the crate has an instance `#[client]`, so it has its own `acmeSdk` entry"

  @state:error
  Scenario: An opener that takes a value named opts is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string opts = 1; }
      """
    And the service directory is a git repository
    And the workspace of the crate "alpha" holds the peer crate "peer-sdk"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the service repository tracks the package.json of the peer "@acme/peer" at "peers/peer-sdk"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(opts: String) -> Result<Session, Error> { body() }
      }
      """
    And the surface "s-alpha" serves the endpoint "acme.v1.Fixtures/SessionClient" through "session_client"
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "parameter `opts` takes a name the generated body owns"

  @state:happy
  Scenario: The function of a bin is no export of the package
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message RunDoArgs { repeated string args = 1; }
      message Ran { bones.sdk.v1.BinOutcome outcome = 1; }
      """
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "do-it")]
          pub async fn run_do(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the package of the crate "alpha" runs the bin "do-it"
    And neither the entry nor the surface of the crate "alpha" names "runDo"
    And the snapshot of the crate "alpha" has no method of the surface "s-alpha"

  @state:happy
  Scenario: A root module holds the async function of a bin
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message RunDoArgs { repeated string args = 1; }
      message Ran { bones.sdk.v1.BinOutcome outcome = 1; }
      """
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1, root)]
      pub mod tools {
          #[export(bin = "do-it")]
          pub async fn run_do(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then every generation succeeded
    And the package of the crate "alpha" runs the bin "do-it"
    And neither the entry nor the surface of the crate "alpha" names "runDo"

  @state:error
  Scenario: A bin name outside the npm spelling is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "Run_It")]
          pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `bin` name matches `^[a-z0-9][a-z0-9-]*$`"

  @state:error
  Scenario: A repeated bin name is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "run")]
          pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
          #[export(bin = "run")]
          pub async fn again(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`bin` on `again`: the name is already the bin of another export"

  @state:error
  Scenario: A sync bin is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(sync, bin = "run")]
          pub fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`bin` goes on a free `async fn` of a `#[client]` module"

  @state:error
  Scenario: A test_only bin is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(test_only, bin = "run")]
          pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `bin` export is not `test_only`"

  @state:error
  Scenario: A bin that takes anything but the arguments is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "run")]
          pub async fn run(args: String) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `bin` export takes exactly one `Vec<String>`, the arguments"

  @state:error
  Scenario: A bin that answers anything but a BinOutcome is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "run")]
          pub async fn run(args: Vec<String>) -> Result<generated::acme::v1::Empty, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`bin` on `run`: it returns `Result<api_bones_sdk::BinOutcome, _>`"

  @state:error
  Scenario: A static inside a client module is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export]
          pub static VIEW: View = View;
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "an `#[export] static` goes outside a `#[client]` module"

  @state:error
  Scenario: A static whose export takes arguments is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export(sync)]
      pub static VIEW: View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a static takes a bare `#[export]`"

  @state:error
  Scenario: A mutable static is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static mut VIEW: View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "it is a `pub static`, never `mut`"

  @state:error
  Scenario: A private static is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      static VIEW: View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "it is a `pub static`, never `mut`"

  @state:error
  Scenario: A static not named in screaming snake case is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static View_one: View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the name is `SCREAMING_SNAKE`"

  @state:error
  Scenario: A static of a path type is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static VIEW: crate::View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "its type is the bare name of a `#[client(object)]` type"

  @state:error
  Scenario: A static of a reference type is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static VIEW: &View = &View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "its type is the bare name of a `#[client(object)]` type"

  @state:error
  Scenario: A static of a type with no class is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static VIEW: Other = Other;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`#[export]` on the static `VIEW`: `Other` is not a `#[client(object)]` type"

  @state:error
  Scenario: A static function of an object type that returns another value is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn text() -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a static of an object type is an `#[export(sync)]` function that returns `Self`"

  @state:error
  Scenario: A static that takes a TypeScript name the package uses is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static INIT: View = View;
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the static `INIT` is the TypeScript const `init`"

  @state:error
  Scenario Outline: A native wrapper refuses an exported static
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(object)]
      pub struct View;
      #[client(object, surface = "s-alpha")]
      impl View {
          #[export(sync)]
          pub fn label_of(&self) -> String { body() }
      }
      #[export]
      pub static VIEW: View = View;
      """
    When the "<language>" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "static object VIEW: the <name> wrapper does not generate an exported static"

    Examples:
      | language | name   |
      | kotlin   | Kotlin |
      | swift    | Swift  |

  @state:error
  Scenario: A js_name that is not camel case is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync, js_name = "Other")]
          pub fn label(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `js_name` matches `^[a-z][A-Za-z0-9]*$`"

  @state:error
  Scenario: A js_name on a constant is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync, js_name = "top")]
          pub const LIMIT: u32 = 1;
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a constant export takes no `js_name`"

  @state:error
  Scenario: A js_name on a host interface method is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(host, proto = generated::acme::v1)]
      pub trait Claims {
          #[export(sync, js_name = "other")]
          fn claim_it(&self) -> bool;
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a host interface method takes no `js_name`"

  @state:error
  Scenario: A js_name that is a reserved word on a free function is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(sync, js_name = "default")]
          pub fn standard() -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`js_name` `default` is a reserved word, which a free function cannot be named"

  @state:error
  Scenario: A js_name that is a member the class already has is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync, js_name = "constructor")]
          pub fn label(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`js_name` `constructor` is a member the class already has"

  @state:error
  Scenario Outline: A native wrapper refuses a renamed export
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync, js_name = "other")]
          pub fn label(&self) -> String { body() }
      }
      """
    When the "<language>" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "`js_name` on label: the <name> wrapper does not rename an export"

    Examples:
      | language | name   |
      | kotlin   | Kotlin |
      | swift    | Swift  |

  @state:error
  Scenario: A client argument given twice is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", root, root)]
      pub mod tools {
          #[export(sync)]
          pub fn ping() -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "this argument is given twice"

  @state:error
  Scenario: A bin with a js_name is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "run", js_name = "other")]
          pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `bin` export takes no `js_name`"

  @state:error
  Scenario: A bin that opens a peer is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod tools {
          #[export(bin = "run", opens = peer_sdk)]
          pub async fn run(args: Vec<String>) -> Result<api_bones_sdk::BinOutcome, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "a `bin` export answers a `BinOutcome`, so it takes no `opens`"

  @state:error
  Scenario: The Kotlin wrapper refuses an async module function
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      pub mod tools {
          #[export]
          pub async fn go() -> Result<generated::acme::v1::Empty, Error> { body() }
      }
      """
    When the "kotlin" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "async function go of `tools`: the Kotlin wrapper does not generate an async function"


  @state:error
  Scenario: The Swift wrapper refuses an async module function
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      pub mod tools {
          #[export]
          pub async fn go() -> Result<generated::acme::v1::Empty, Error> { body() }
      }
      """
    When the "swift" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "async function go of `tools`: the Swift wrapper does not generate an async function"


  @state:error
  Scenario: The Kotlin wrapper refuses an optional return
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn nick(&self) -> Option<String> { body() }
      }
      """
    When the "kotlin" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "optional return of nick of `Device`: the Kotlin wrapper does not generate an optional return"

  @state:error
  Scenario: The Swift wrapper refuses an optional return
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn nick(&self) -> Option<String> { body() }
      }
      """
    When the "swift" wrapper of the crate "alpha" is generated over its bindings
    Then the generation is refused with "optional return of nick of `Device`: the Swift wrapper does not generate an optional return"

  @state:error
  Scenario: An optional return of two types is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn nick(&self) -> Option<String, String> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "Option takes exactly one type"

  @state:error
  Scenario: An optional return of a message is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn nick(&self) -> Option<generated::acme::v1::Empty> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "an optional return is of a scalar"

  @state:error
  Scenario: An error enum that yields no code is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the crate "alpha" has the source
      """
      #[error(emitter = "svc")]
      pub enum CoreError {}
      #[client(surface = "s-alpha")]
      impl Device {
          #[export(sync)]
          pub fn label(&self) -> String { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`CoreError` yields no error code"

  @state:error
  Scenario: A peer crate whose surfaces have two TypeScript packages is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/other"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "the surfaces of the crate have 2 typescript packages in common, not one: @acme/other, @acme/peer"

  @state:error
  Scenario: A peer opened outside a git repository is refused
    Given a service with the crate "alpha" published as "@acme/alpha"
    And the contract of the crate "alpha" also declares
      """
      message SessionClientArgs { string origin = 1; }
      """
    And the workspace of the crate "alpha" holds the peer crate "peer-sdk"
    And the SPEC lists the peer crate "peer-sdk" for the TypeScript package "@acme/peer"
    And the crate "alpha" has the source
      """
      #[client(object, credential)]
      pub struct Session;
      #[client(object, surface = "s-alpha")]
      impl Session {
          #[export(sync)]
          pub fn base_url(&self) -> String { body() }
      }
      #[client(surface = "s-alpha", proto = generated::acme::v1)]
      pub mod fixtures {
          #[export(opens = peer_sdk)]
          pub async fn session_client(origin: String) -> Result<Session, Error> { body() }
      }
      """
    When the wrapper is generated for the crate "alpha"
    Then the generation is refused with "`git rev-parse` failed in"

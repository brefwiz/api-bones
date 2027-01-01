# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [57.5.4] - 2027-01-01

### Other

- updated the following local packages: api-bones-i18n

## [57.5.3] - 2027-01-01

### Fixed

- *(sdk-call-gen)* forward error infos and plan requirement from the TypeScript lane

## [57.5.2] - 2026-12-31

### Fixed

- *(sdk-call-gen)* the TypeScript lane reports what the caller sent and was refused

## [57.5.1] - 2026-12-31

### Fixed

- *(connect)* a throttle wait past the deadline returns the last 429

### Fixed

- *(connect)* a throttle wait past the deadline returns the last 429

## [57.5.0] - 2026-12-30

### Added

- *(sdk)* opt-in source refusal and sensitive relayed credential header

## [57.4.0] - 2026-12-30

### Added

- *(protos)* add the organization-administrators capability audience

## [57.3.0] - 2026-12-30

### Added

- *(protos)* add purchaser and organization-people audiences and PlanRequirement

## [57.2.4] - 2026-12-30

### Other

- Merge pull request 'feat(automation): a product marks the read that checks a subject kind' (#474) from feat/subject-check-contract into rc

## [57.2.3] - 2026-12-29

### Fixed

- *(sdk-gen)* build-ts asks for the cdylib at build time

## [57.2.2] - 2026-12-29

### Fixed

- *(transport)* admit a named operator peer through an intermediate that may vouch for it

## [57.2.1] - 2026-12-29

### Fixed

- *(transport)* replay once when TCP connect is refused or times out

## [57.2.0] - 2026-12-29

### Added

- *(transport)* make the server trust SPIFFE ID optional under Node

## [57.1.0] - 2026-12-28

### Added

- *(transport)* expose the caller's own SPIFFE ID, add a server-only transport

## [57.0.0] - 2026-12-28

### Fixed

- *(transport)* [**breaking**] an operator's server ID alone admits its peer

## [56.0.4] - 2026-12-28

### Fixed

- *(sdk-lane)* release lane ids on last drop

## [56.0.3] - 2026-12-28

### Fixed

- *(sdk-gen)* raise the generated wrapper's runtime floor to 0.20.2

## [56.0.2] - 2026-12-28

### Fixed

- *(sdk-runtime-ts)* a destination check that throws refuses the destination

## [56.0.1] - 2026-12-27

### Fixed

- *(connect-ts)* keep RateLimitedError on shared reads

## [56.0.0] - 2026-12-27

### Added

- *(connect)* [**breaking**] retire stale reads and add the TypeScript operator peer

## [55.0.4] - 2026-12-27

### Fixed

- *(sdk-runtime)* a connection closed during its handshake no longer kills the process

## [55.0.3] - 2026-12-26

### Fixed

- *(sdk-call-gen)* a TypeScript lane credential names its peers

## [55.0.2] - 2026-12-26

### Fixed

- *(sdk-call-gen)* a static TypeScript lane call may return a kept object

## [55.0.1] - 2026-12-26

### Fixed

- *(connect-ts)* let a CommonJS caller require every entry point

## [55.0.0] - 2026-12-26

### Added

- [**breaking**] judge lane passes on their union and relay a credential on pinned sends

## [54.1.0] - 2026-12-25

### Added

- *(automation)* an automation declares the records it is a procedure for

## [54.0.0] - 2026-12-25

### Fixed

- *(connect-ts)* [**breaking**] optional spiffe-client peer; no replay after EPIPE on a destroyed TLS socket

## [53.0.1] - 2026-12-25

### Fixed

- *(connect-ts)* type a method as paged only for the runtime paging shape

## [53.0.0] - 2026-12-25

### Fixed

- *(connect)* [**breaking**] refuse an in-fleet host with no client certificate

## [52.0.0] - 2026-12-25

### Fixed

- *(transport)* [**breaking**] bound a workload trust bundle apart from a caller's anchor

## [51.1.0] - 2026-12-24

### Added

- *(annotations)* let DefaultRole include roles and consume groups

## [51.0.1] - 2026-12-24

### Other

- Merge pull request 'feat(annotations): let an entity resolver look saved values up' (#453) from feat/entity-resolver-lookup into rc

## [51.0.0] - 2026-12-24

### Added

- *(sdk)* [**breaking**] a Node session calls a fleet server under a stated server trust

## [50.1.1] - 2026-12-23

### Fixed

- *(transport)* state the Workload API's gRPC refusal

## [50.1.0] - 2026-12-22

### Added

- *(transport)* operator-credential constructor; ship wasm glue declarations

## [50.0.1] - 2026-12-22

### Fixed

- *(sdk-call-gen)* spell lane schemas through their namespaces and cast whole-message oneofs

## [50.0.0] - 2026-12-22

### Added

- *(sdk-gen)* [**breaking**] build only the published TypeScript module on request

## [49.5.0] - 2026-12-21

### Added

- *(connect)* emit a tracing event for every repeated throttle

## [49.4.0] - 2026-12-20

### Added

- *(protos)* let an RPC admit a person relayed by the permission's owner

## [49.3.1] - 2026-12-18

### Fixed

- *(connect-ts)* register the public-write transport as a platform transport

## [49.3.0] - 2026-12-17

### Added

- *(connect)* publish the throttle wait ceiling the call retries within

## [49.2.1] - 2026-12-16

### Other

- Merge pull request 'feat(protos): add agent disclosure options and the additive MCP hint' (#432) from feat/mcp-additive-and-personal-data into rc

## [49.2.0] - 2026-12-16

### Added

- *(connect)* browser public_write transport over the Rust proof core

## [49.1.0] - 2026-12-16

### Added

- public-write proof client in the Rust core

## [49.0.0] - 2026-12-16

### Fixed

- *(sdk-call-gen)* [**breaking**] check a raised error against every package of a typescript lane

## [48.0.0] - 2026-12-16

### Added

- *(sdk)* [**breaking**] share concurrent identical reads in the Rust call layer

## [47.1.0] - 2026-12-15

### Added

- *(connect-ts)* share concurrent identical reads in the web transport

## [47.0.0] - 2026-12-14

### Added

- *(protos)* platform-operators capability audience

### Breaking changes merged after the version was prepared

- feat(sdk-testkit)!: drive several wrapper packages from one typescript lane
- feat(sdk-testkit)!: drive several wrapper packages from one typescript lane

## [46.3.2] - 2026-12-14

### Fixed

- *(sdk-gen)* lazy catalog loader table, bones/v1 protos from the runtime

## [46.3.1] - 2026-12-14

### Fixed

- *(sdk)* one retry owner for a list page

## [46.3.0] - 2026-12-13

### Added

- *(protos)* add AuthzRule.admits

### Added

- *(protos)* `AuthzRule.admits`: scopes a handler reads to widen what it does; the gate never requires them

## [46.2.0] - 2026-12-13

### Added

- *(protos)* add the bones.v1.translatable field option

## [46.1.0] - 2026-12-13

### Added

- *(sdk-client)* client SDK identity header, formatter and parser

## [46.0.0] - 2026-12-11

### Added

- *(sdk-gen)* [**breaking**] a client opened over a shared client

## [45.0.0] - 2026-12-11

### Fixed

- *(sdk-gen)* [**breaking**] a bin's function is no export of its package

## [44.0.0] - 2026-12-11

### Fixed

- *(sdk-gen)* [**breaking**] synchronous per-client open

## [43.0.0] - 2026-12-11

### Added

- *(sdk-gen)* [**breaking**] per-client open, one-call census, size ceiling

## [42.3.0] - 2026-12-10

### Added

- *(sdk-gen)* descriptor-free enum name unions for the TypeScript wrapper

### Other

- *(release)* metadata for rc at de5949590da8

## [42.2.0] - 2026-12-10

### Added

- *(connect-ts)* resume a list at a former cursor

## [42.1.1] - 2026-12-10

### Fixed

- *(connect)* retry a compressed throttle refusal

## [42.1.0] - 2026-12-10

### Added

- *(connect)* add ThrottleRetryTransport for bare generated clients

## [42.0.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] resume a ListCall at a former cursor

## [41.0.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] generate host query, peer openers, bins, static and root exports, and error code readers

## [40.1.1] - 2026-12-10

### Fixed

- *(connect-ts)* keep refusal details on rate limits and retry events

## [40.1.0] - 2026-12-09

### Added

- *(transport)* open a peer's connection ahead of its first request

## [40.0.0] - 2026-12-09

### Added

- *(sdk)* [**breaking**] send the session's locale on every call (#374 W1b)

## [39.3.0] - 2026-12-08

### Added

- *(connect)* add the api-bones-connect-l2 library surface (#374 W1)

## [39.2.0] - 2026-12-08

### Added

- *(protos)* add the bones.v1.default_roles service option

### Added

- *(protos)* `bones.v1.default_roles` service option and the `DefaultRole` message: the roles a product asks for in every organization that enables it

## [39.1.3] - 2026-12-08

### Fixed

- *(sdk-gen)* refuse an unsupported api-bones-sdk-macros version by name

## [39.1.2] - 2026-12-08

### Fixed

- *(sdk-call-gen)* the TypeScript test lane calls test_only exports

## [39.1.1] - 2026-12-08

### Fixed

- *(connect)* keep the CSRF token a revoked-session refusal hands back

## [39.1.0] - 2026-12-08

### Added

- *(i18n)* add English texts for the canonical Connect status names

## [39.0.0] - 2026-12-08

### Added

- *(sdk-gen)* [**breaking**] keep test_only exports out of published packages

## [38.0.0] - 2026-12-07

### Added

- *(sdk)* [**breaking**] answer proto from hosts, pin dialed servers, read errors typed

## [37.0.1] - 2026-12-07

### Fixed

- *(sdk)* renew and end a session only for a refusal the credential source claims

## [37.0.0] - 2026-12-07

### Fixed

- *(sdk)* [**breaking**] let an in-fleet call through a transport that holds a client certificate

## [36.0.0] - 2026-12-07

### Fixed

- *(transport)* [**breaking**] ask the platform Workload API socket with spiffe-client 0.56

## [35.1.0] - 2026-12-07

### Added

- *(transport)* native ambient Workload API transport with a peer policy

## [35.0.0] - 2026-12-07

### Added

- *(sdk-macros)* [**breaking**] export streams from #[client(object)] impls

## [34.0.1] - 2026-12-06

### Other

- *(connect-ts,i18n-ts)* keep what the eager path needs apart from what only lazy chunks load

## [34.0.0] - 2026-12-06

### Added

- *(sdk)* [**breaking**] redaction, peer policy, pinned peers, baggage and Node call routing in the Rust core

## [33.0.1] - 2026-12-06

### Fixed

- *(connect-ts)* render errors without loading Connect or protobuf

## [33.0.0] - 2026-12-05

### Added

- *(sdk)* [**breaking**] server peer sets, peer policy and retained bytes hosts

## [32.0.0] - 2026-12-04

### Added

- *(sdk)* [**breaking**] client identity, host interfaces, oneof wrappers and the page-bridge lane

## [31.0.1] - 2026-12-04

### Fixed

- *(connect-ts)* a leaf ./retry entry and a lazy catalog loader table

## [31.0.0] - 2026-12-04

### Other

- *(sdk-mutation-canary)* [**breaking**] make the nightly canary run; bump brefwiz-cucumber-steps

## [30.0.1] - 2026-12-03

### Other

- *(batch)* decode a batch client descriptor once per process

## [30.0.0] - 2026-12-03

### Added

- *(i18n)* [**breaking**] keep ty-PF as a UI and error locale beside the platform set

## [29.1.0] - 2026-12-03

### Added

- *(connect-ts)* platform clients send the viewer's locale as Accept-Language

## [29.0.0] - 2026-12-03

### Added

- *(sdk-testkit)* [**breaking**] TypeScript lane over a unix socket; publish testkit and call-gen privately

## [28.5.2] - 2026-12-03

### Fixed

- *(page)* a source that cannot answer ends a list walk as unavailable

## [28.5.1] - 2026-12-02

### Other

- *(release)* metadata for rc at ad6a4286a444

## [28.5.0] - 2026-12-02

### Added

- *(i18n)* publish locale negotiation as a peer-free npm package

## [28.4.0] - 2026-12-02

### Added

- *(i18n)* content locale negotiation for stored per-locale content

## [28.3.0] - 2026-12-02

### Added

- *(batch)* renew a refused credential once

## [28.2.1] - 2026-12-01

### Other

- Merge pull request 'feat(batch): Paged<C> wrapper so any transport can page generated lists' (#346) from feat/paged-wrapper into rc

## [28.2.0] - 2026-12-01

### Added

- *(protos)* add bones.v1.PostalAddress, StructuredDataFragment and StructuredEvent

## [28.1.0] - 2026-12-01

### Added

- *(i18n)* bones.v1.docs_public method option and the canonical @state catalog

## [28.0.0] - 2026-12-01

### Added

- *(sdk-testkit)* [**breaking**] generate every language's sdk-call e2e from the Rust cucumber steps

## [27.0.0] - 2026-11-30

### Added

- *(sdk)* [**breaking**] one Rust list walk behind generated TypeScript, Kotlin and Swift wrappers

## [26.0.2] - 2026-11-29

### Fixed

- *(sdk-gen)* guard every Kotlin FfiHost hook so a throwing hook cannot leak the credential

## [26.0.1] - 2026-11-29

### Other

- *(sdkspec)* lock sdk-call mobile matrix

## [26.0.0] - 2026-11-28

### Added

- *(protos)* ServiceOptions declares invitation reference namespaces

### Breaking changes merged after the version was prepared

- feat(sdk)!: polyglot SDK foundation with TypeScript, Kotlin and Swift wrappers (epic #242 stage 1)
- feat(sdk)!: anchored-peer profile with connect-time destination refusal
- feat(sdk)!: Node host exchange for workload identity
- feat(batch)!: fixed 768 KiB request limit and explicit batches of message items
- feat(sdk-macros)!: an export takes its request message whole
- fix(sdk-call)!: a batch's budget starts at its first read
- fix(sdk-gen)!: package manifest derives access, files and toolchain ranges from the package
- feat(sdk-macros)!: handle-returning exports are plain functions
- feat(sdk-macros)!: export free and associated sync functions and constants
- feat(sdk-gen)!: refuse a package that tracks source the generator does not own; re-export the enum and schema values of signature types
- feat(sdk-model)!: l2-methods carries type, rust, surface and kind; names and endpoints scope per surface and Type

## [25.0.0] - 2026-11-27

### Fixed

- *(tls)* [**breaking**] library crates select webpki roots; native roots are the binary's choice

## [24.0.0] - 2026-11-27

### Added

- *(sdk-gen)* [**breaking**] one wrapper per declared npm package

## [23.1.0] - 2026-11-27

### Added

- *(sdk-gen)* publish the generated test-service wrapper with a runtime peer range

## [23.0.0] - 2026-11-27

### Added

- *(sdk)* [**breaking**] the Rust core owns Retry-After and per-call prefetch; the test service scripts failing, counted expiry and widget parts

### Other

- *(release)* metadata for #268
- Merge pull request 'feat(i18n,connect): build helper and bin that embed and check an emitter's error catalogs' (#268) from feat/catalog-embed-helper into rc

## [22.4.0] - 2026-11-27

### Added

- *(connect)* retry-after refusal primitive and client reader

## [22.3.0] - 2026-11-27

### Added

- *(reach)* call-failure reach class and replay rule

## [22.2.1] - 2026-11-27

### Fixed

- *(sdk-gen)* generate the wrapper into src/generated where the package lane looks

## [22.2.0] - 2026-11-27

### Added

- *(sdk-gen)* publish the generated test-service wrapper with a runtime peer range

## [22.1.0] - 2026-11-26

### Added

- *(sdk)* publish the test service Layer 2 crate and run its TypeScript service as a package bin

## [22.0.0] - 2026-11-26

### Added

- *(sdk-gen)* [**breaking**] resolve wrapper package metadata from cargo metadata and expose from_host options

## [21.0.0] - 2026-11-26

### Other

- *(coverage)* ratchet the line and function floor to 96 and share one recipe locally and in CI

### Changed

- **`api-bones-otel` 0.1.2:** declares itself an ES module (`"type": "module"`,
  types-first `exports`, `require` kept).

### Breaking changes merged after the version was prepared

- feat(sdk)!: typed list/watch/batch calls with per-identity revision cache, and the TypeScript wrapper package
- feat(sdk)!: typed list/watch/batch calls with per-identity revision cache, and the TypeScript wrapper package
- feat(sdk): L2 call helper, sdk-call surface and wasm-size probe

## [20.0.0] - 2026-11-23

### Added

- *(connect-ts)* [**breaking**] caller injects the peer path rule required by spiffe-client 0.46

### Breaking changes merged after the version was prepared

- feat(connect-ts)!: caller injects the peer path rule required by spiffe-client 0.46

## [19.1.0] - 2026-11-21

### Added

- *(protos)* bones.v1.error_args declares an error code's typed arguments

## [19.0.1] - 2026-11-21

### Other

- updated the following local packages: api-bones-i18n

## [19.0.0] - 2026-11-21

### Added

- *(i18n)* localize backend errors from codes and typed args in the viewer's locale

## [18.0.0] - 2026-11-20

### Added

- feat!(protos,error): typed ErrorArg args on ErrorInfo/ValidationFailure; problem+json error_info

## [17.13.0] - 2026-11-20

### Added

- *(proto)* AttributeDimension carries a label

## [17.12.0] - 2026-11-20

### Added

- *(connect-ts)* mapListCall adapts a ListCall to domain types

## [17.11.0] - 2026-11-20

### Added

- *(protos)* bones.v1 value format and field reference options

## [17.10.0] - 2026-11-17

### Added

- *(connect)* framework-free TLS roots and chrono without clock

## [17.9.2] - 2026-11-17

### Fixed

- *(connect-ts)* accept spiffe-client 0.45 beside quorumauth-sdk 0.48

## [17.9.1] - 2026-11-16

### Fixed

- *(protos)* classify every PageResponse and OffsetPageResponse field

## [17.9.0] - 2026-11-16

### Added

- *(protos)* a relay-only capability audience

## [17.8.1] - 2026-11-15

### Fixed

- *(connect)* honour Retry-After on refused calls and throw RateLimitedError

## [17.8.0] - 2026-11-15

### Added

- *(types)* publish the core types and their JSON Schema as @brefwiz/api-bones-types

## [17.7.0] - 2026-11-15

### Added

- *(protos)* a contract flags a provided capability as one whose holders approve a class of action

## [17.6.0] - 2026-11-15

### Added

- *(protos)* a keyed write is scoped to its principal, embeds no second key, and a body-less one has no conflict

## [17.5.0] - 2026-11-15

### Added

- *(protos)* a keyed write declares its idempotency key, single and batch alike

## [17.4.0] - 2026-11-13

### Added

- *(batch,nested-write)* an existing record is an item's own refusal; a nested write may name a sibling service's method

## [17.3.0] - 2026-11-13

### Added

- *(automation)* nested_write_of children are the named write's child, never on a read

## [17.2.0] - 2026-11-12

### Added

- *(batch_of)* a batch keeps its single's idempotency level; write batches and the aborted item outcome

## [17.1.0] - 2026-11-12

### Added

- *(annotations)* a broker scope can be implied by a capability

## [17.0.0] - 2026-11-11

### Added

- [**breaking**] api-bones-transport, the one fleet Connect client transport

### Changed

- *(connect)* **breaking:** `connect_http_client`, `fleet_http_client`, `fleet_client_builder`, `FLEET_CONNECT_BOUND` and `failed_to_connect` leave `api_bones::connect`; every Connect client is built from `api_bones_transport::HttpTransport` (`fleet`, `tls`, `h2c`), and the bound and `failed_to_connect` live there. A plaintext `connect_http_client` now builds `HttpTransport::h2c()`, which has connectrpc's default connect bounds (5 s TCP, 20 s establishment) instead of the 250 ms fleet bound, which only the mTLS `fleet` transport carries.

## [16.5.0] - 2026-11-11

### Added

- *(bones)* declare delegation template types in provider contracts

## [16.4.2] - 2026-11-11

### Fixed

- *(connect)* tree-shakeable package so consumers ship only what they import

## [16.4.1] - 2026-11-10

### Fixed

- *(connect-web)* the first unsafe call carries the last CSRF token the server named

## [16.4.0] - 2026-11-08

### Added

- *(protos)* add bones.v1.nested_write_of for atomic nested child writes

## [16.3.0] - 2026-11-07

### Added

- *(connect)* bound fleet connection establishment

## [16.2.0] - 2026-11-06

### Added

- *(page)* pages report whether another page follows

## [16.1.1] - 2026-11-06

### Fixed

- *(batch)* paged clients bind without batch siblings

## [16.1.0] - 2026-11-06

### Added

- *(sdk)* paged client fails closed, platform composition, Rust paging emitter

## [16.0.1] - 2026-11-06

### Fixed

- *(connect-ts)* every bundled copy on a page shares one CSRF synchronizer

## [16.0.0] - 2026-11-05

### Fixed

- *(protos)* [**breaking**] TextConstraints.max_length carries explicit presence

### Changed

- *(protos)* **breaking:** `bones.v1.TextConstraints.max_length` is `optional uint32` (same tag; Rust `Option<u32>`, TypeScript `number | undefined`), satisfying the proto-presence law.

### Added

- Canonical typed field definitions, stable enum option references, and pure definition/value validation in `api-bones-fields`.

### Breaking changes merged after the version was prepared

- fix(protos)!: TextConstraints.max_length carries explicit presence
- fix(protos)!: TextConstraints.max_length carries explicit presence

## [15.0.0] - 2026-11-05

### Fixed

- *(protos)* [**breaking**] prefix bones.v1 Total.Kind values with KIND_

### Other

- *(release)* metadata for #196

### Breaking changes merged after the version was prepared

- fix(protos)!: prefix bones.v1 Total.Kind values with KIND_

## [14.4.0] - 2026-11-04

### Added

- *(connect)* shared retry policy and request retry helper for SDK consumers.

## [14.3.0] - 2026-11-04

### Added

- *(automation)* validate documents against admitted manifests

## [14.2.0] - 2026-11-02

### Added

- *(protos)* instance_of and defaulted_from options for overridable defaults

## [14.1.0] - 2026-11-01

### Added

- *(stream)* rotate a long-lived stream on a drain notice

## [14.0.0] - 2026-11-01

### Fixed

- *(connect-ts)* [**breaking**] peer spiffe-client ^0.44.0 so quorumauth-sdk 0.46 consumers resolve one copy

### Breaking changes merged after the version was prepared

- fix(connect-ts)!: peer spiffe-client ^0.44.0 so quorumauth-sdk 0.46 consumers resolve one copy
- fix(connect-ts)!: peer spiffe-client ^0.44.0 so quorumauth-sdk 0.46 consumers resolve one copy

## [13.0.0] - 2026-11-01

### Added

- *(stream)* move the StreamControl codec into api-bones-stream; Checkpoint carries its epoch

## [12.6.0] - 2026-10-31

### Added

- *(protos)* add bones.v1.StreamControl, the stream-control constants and the control-only frame codec

## [12.5.1] - 2026-10-28

### Other

- *(license)* clear license-boundary errors

## [12.5.0] - 2026-10-26

### Added

- *(protos)* meaning field option beside the classification option

## [12.4.0] - 2026-10-26

### Added

- *(connect-node)* a node transport can close its agent

## [12.3.1] - 2026-10-26

### Fixed

- *(connect-ts)* close idle sockets before the server does and replay stale-connection resets

## [12.3.0] - 2026-10-24

### Added

- *(connect)* pinned-peer TLS for callers that hold no SVID

## [12.2.0] - 2026-10-24

### Added

- *(automation)* refuse a batch_of that names no sibling or widens its authorization

## [12.1.0] - 2026-10-20

### Added

- *(connect)* export the CSRF synchronizer replay rule in Rust and TypeScript

## [12.0.1] - 2026-10-19

### Fixed

- *(mempalace)* restore rooms key in mempalace.yaml

## [12.0.0] - 2026-10-17

### Added

- *(automation)* [**breaking**] manifest compiler, DSSE signature and policy schema refusal

### Added

- *(protos)* automation surface declaration: `automation_trigger`, `automation_action` and `classification` options, and the signed automation manifest contract

### Breaking changes merged after the version was prepared

- feat(automation)!: manifest compiler, DSSE signature and policy schema refusal

## [11.0.1] - 2026-10-16

### Fixed

- *(connect-web)* the browser transport echoes the BFF's CSRF synchronizer from its answers and retries once when refused for a stale one

## [11.0.0] - 2026-10-09

### Added

- *(bones)* [**breaking**] resource and call_shape options; call shape leaves McpProjection
- *(connect)* the anonymous lane keeps the caller's origin

### Other

- *(connect)* the anonymous lane carries exactly the protocol headers and the origin

### Breaking changes merged after the version was prepared

- feat(bones)!: resource and call_shape options; call shape leaves McpProjection
- feat(bones)!: resource and call_shape options; call shape leaves McpProjection

## [10.0.0] - 2026-10-09

### Added

- *(connect)* public reads go only through a separate anonymous transport
- *(connect)* mirror the TypeScript policy reader; add the anonymous public lane
- *(connect)* send policy-eligible unary reads as Connect GET
- *(connect)* ConnectCode wire-level error code
- *(connect-ts)* workloadPeer reaches a named workload in this workload's organization over pinned mTLS
- *(connect)* carry the emitted error code through ErrorInfo and the SDK error text

### Fixed

- keep lint-only edits lint-only and prove the error type mode
- *(reqwest)* [**breaking**] point api-bones-reqwest and api-bones-test READMEs at the api-bones 9 releases
- [**breaking**] conform api-bones to canonical checks
- *(connect)* shorten doc summaries, drop a redundant clone in the GET tests
- *(connect)* name the recorded request tuple in the GET tests
- *(connect)* read the policy document with its own typed reader
- *(connect)* share policy document reader; own mod.rs in the GET feature
- *(connect)* satisfy pedantic lints in ConnectCode
- *(connect)* export the error-info readers, refresh the wire fixture
- *(connect)* drop the version from ErrorInfo, reject malformed details, run every internal lane
- *(connect)* close the error-info feature surface and run its lanes

### Other

- *(connect)* prove ConnectCode through an internal feature
- *(campaign)* declare release tooling ownership for exposed crates
- *(campaign)* use canonical Renovate preset
- *(campaign)* publish releases with repository release identity
- *(campaign)* keep Rust test lanes running after failures
- Revert "fix(ci): publish release with repository release identity"
- Revert "fix(ci): collect failures across Rust test lanes"
- Revert "fix(release)!: declare public dependency compatibility releases"
- *(campaign)* route cached Rust packaging to ram-build
- *(release)* metadata for #138

### Breaking changes merged after the version was prepared

- fix(reqwest)!: point api-bones-reqwest and api-bones-test READMEs at the api-bones 9 releases
- fix!: conform api-bones to canonical checks
- chore(campaign): declare breaking public dependency compatibility
- chore(campaign): declare breaking public dependency compatibility
- chore(campaign): declare exposed dependency compatibility change

## [9.0.2] - 2026-10-04

### Fixed

- *(release)* [**breaking**] declare public dependency compatibility releases
- *(deps)* use canonical Renovate preset
- *(ci)* collect failures across Rust test lanes
- *(ci)* publish release with repository release identity

## [9.0.1] - 2026-10-03

### Fixed

- *(connect)* accept canonical method policy schema v2

## [9.0.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.6...api-bones-v9.0.0) - 2026-10-02

### Added

- *(connect)* read NON_IDEMPOTENT and SENSITIVE method-policy values

### Other

- *(connect)* NON_IDEMPOTENT methods get the default precondition in both languages

## [8.2.6](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.5...api-bones-v8.2.6) - 2026-10-02

### Fixed

- *(ci)* align rc tree-proof dependencies and ref guards

## [8.2.5](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.4...api-bones-v8.2.5) - 2026-10-01

### Fixed

- *(deps)* patch vulnerable test tooling dependencies

## [8.2.4](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.3...api-bones-v8.2.4) - 2026-09-29

### Fixed

- *(connect-ts)* declare the facts slot type
- *(connect-ts)* mark and replay undelivered HTTP/2 requests, keep idle sessions alive

### Other

- *(connect-ts)* drive HTTP/2 goaway and keepalive tests through faithful peers

## [8.2.3](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.2...api-bones-v8.2.3) - 2026-09-29

### Fixed

- *(connect-ts)* replay requests whose connection never opened

## [8.2.2](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.1...api-bones-v8.2.2) - 2026-09-29

### Fixed

- *(connect-ts)* replay requests the connection proves never left the client

### Other

- *(connect-ts)* drive the undelivered-retry contract through the transport entry point

## [8.2.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.2.0...api-bones-v8.2.1) - 2026-09-29

### Other

- regenerate rc-tree-proof gate and verdict job, wire direct needs so gated jobs run

## [8.2.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.1.1...api-bones-v8.2.0) - 2026-09-29

### Added

- *(merge-train)* apply rc-tree-proof to this repo's own workflow

## [8.1.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.1.0...api-bones-v8.1.1) - 2026-09-28

### Fixed

- *(release)* move npm packages onto derived package lanes

## [8.1.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.0.4...api-bones-v8.1.0) - 2026-09-28

### Added

- *(connect-ts)* close the onRetry surface with a Gherkin contract
- *(connect-ts)* 0.7.0 -- observe individual retry attempts via onRetry

### Fixed

- *(connect-ts)* resolve the shared step fixture by its real extension
- *(connect-ts)* tag retry observability TS-only, dedupe step fixtures

## [8.0.4](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.0.3...api-bones-v8.0.4) - 2026-09-28

### Other

- the verification workflow never runs on main

## [8.0.3](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.0.2...api-bones-v8.0.3) - 2026-09-28

### Fixed

- *(test)* the scoped-pool wire test runs over h2c, so its one-connection check cannot race

## [8.0.2](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.0.1...api-bones-v8.0.2) - 2026-09-28

### Other

- *(tiers)* a push to main runs the release chain only

## [8.0.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v8.0.0...api-bones-v8.0.1) - 2026-09-26

### Fixed

- *(connect-ts)* bump to 0.6.0 -- the precondition interceptor never published

### Other

- *(ci)* drop the retired CI logs mirror wiring

## [8.0.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v7.0.1...api-bones-v8.0.0) - 2026-09-26

### Added

- *(connect)* Rust client transport carries the same default If-Match
- *(connect-ts)* default If-Match precondition on mutating Connect calls

### Fixed

- *(connect)* [**breaking**] the Connect If-Match check matches RFC 9110 and the HTTP-side ETag
- *(connect)* drop a doc link to a private module
- *(connect)* route the TS precondition canary through the real transport

### Other

- give the verdict job registry credentials, reorder main.yml for legibility
- enrol every workflow in the shared verdict job
- *(connect)* prove the If-Match precondition through Gherkin, not unit tests alone
- *(connect)* declare connect-precondition as a dual-language SDK surface

## [7.0.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v7.0.0...api-bones-v7.0.1) - 2026-09-26

### Fixed

- *(pagination)* the crate builds on alloc alone again, and CI proves it every run
- *(cds-job-shape)* merge twin jobs that held the same DAG position
- *(lint-suppression)* reword the comment to not spell out an attribute
- *(duplication)* parameterize the invalid-json-body test pair
- *(upstream-source-custody)* remove five clean lint suppressions

## [7.0.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.14.4...api-bones-v7.0.0) - 2026-09-25

### Added

- *(connect-ts)* [**breaking**] 0.5.0 — a public read names its organization in orgField
- *(connect-ts)* the public lane is a declared surface with its own contract
- *(connect-ts)* the webapp profile sends public reads to the public lane

### Fixed

- *(release)* shorten the publish job name so its node label is unique
- *(release)* the npm publish runs in the same run that mints its tag
- *(pagination)* update arbitrary/fake generators and smoke tests for the new maximum
- *(pagination)* one platform maximum page size, not two contradicting numbers
- *(connect-ts)* a same-origin base URL has a public lane too

### Other

- *(pagination)* prove the single MAX_LIMIT constant via internal-bdd
- no Podman sidecar on a pull-request job
- *(connect)* 0.4.0 — public reads reach the public lane

## [6.14.4](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.14.3...api-bones-v6.14.4) - 2026-09-23

### Fixed

- *(connect)* make with_bearer replace, not append, the authorization header

## [6.14.3](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.14.2...api-bones-v6.14.3) - 2026-09-23

### Fixed

- *(ci)* the two jobs that reach a container engine get one
- *(ci)* place every job on the Kubernetes hatchery
- *(deps)* floor connectrpc at 0.9.1 to clear RUSTSEC-2026-0304

## [6.14.2](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.14.1...api-bones-v6.14.2) - 2026-09-18

### Fixed

- *(ci)* checkout reads depth, not fetch-depth
- *(deps)* rustls 0.23.45 for RUSTSEC-2026-0285
- *(connect)* the root entry stays runtime-agnostic

### Other

- *(connect)* 0.3.3 — the root entry stays runtime-agnostic

## [6.14.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.14.0...api-bones-v6.14.1) - 2026-09-14

### Other

- 🎉 Release 0.3.2

## [6.14.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.13.0...api-bones-v6.14.0) - 2026-09-14

### Added

- *(connect)* record TLS state beside the connection facts

## [6.13.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.12.0...api-bones-v6.13.0) - 2026-09-08

### Added

- *(contract)* a TypeScript step lane beside the corpus, symmetric with Rust
- *(connect)* the paired retry surface is a Gherkin contract both languages answer
- *(release)* give the npm axis a tag minter, and release-plz its dependency token
- *(connect)* pair the retry vocabulary across both languages, and prove it
- *(connect)* acquire client TLS from the Workload API by default

### Fixed

- *(ci)* keep the harness-free contract lane out of the nextest run
- *(ci)* run the contract lane where npm credentials already exist
- *(contract)* run the Rust lane through the platform BDD primitive
- *(ci)* give the declared SDK languages their publish rehearsals
- *(ci)* route ready-release-go branches off the heavy lanes
- *(connect-ts)* a request that never reached the server is unavailable, not internal
- *(lint)* re-pin the toolchain to what CI runs, and clear what that surfaced
- *(connect)* default the wire encoding to proto, as the platform declares
- *(connect)* say the crate is unpublishable rather than pick a wrong registry
- *(connect)* resolve the brefwiz registry and ship where the dependency does

### Other

- state what the contract lane is, not how it came to be
- rustfmt the migrated connect spec call sites
- *(deps)* consolidate the dependency and advisory backlog
- *(axum)* factor the ready-future extractor into one macro
- rustfmt the rewritten extractors
- *(ci)* clear two pre-existing gates blocking every branch

## [6.12.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.11.0...api-bones-v6.12.0) - 2026-08-16

### Added

- *(protos)* declare provider capabilities on services
- *(connect)* carry partial trust chains and a default deadline
- *(connect)* carry an mTLS client identity through the Node transport
- *(connect)* explain a Node connection-write failure

### Other

- *(connect)* release @brefwiz/api-bones-connect 0.3.0

## [6.11.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-v6.10.0...api-bones-v6.11.0) - 2026-08-15

### Added

- *(connect)* own which failures may be replayed, not just how long to wait
- *(connect-ts)* scopedCallOptions — named per-call credential scoping
- *(connect)* per-call credential scoping for generated Connect clients
- *(release)* split the two publish axes and give every package an owner
- *(release)* give the eight publishable crates an owner, and wire the rest
- *(connect-ts)* publish to the brefwiz registry from CDS

### Fixed

- *(release)* build before rehearsing the pack, so the rehearsal means something
- *(release)* name the publish registry instead of spelling it out
- *(release)* publish the npm surface to the registry its consumers resolve
- *(ci)* emit TypeScript type relations so the typed tier can see the npm packages
- *(docs)* drop the redundant payload hint clippy and rustdoc disagree on
- *(docs)* add a doc gate and repair the links it found
- *(docs)* repair three intra-doc links rustdoc could never resolve
- *(ci)* declare the library release surface honestly and split the crate axis
- *(ci)* correct the release wiring the shape checks rejected
- *(ci)* correct the workflow shape the canonical checks rejected
- *(ci)* emit the JUnit the test composite consumes
- *(ci)* correct two MIT files claiming proprietary, and close three gates
- *(ci)* give the checks composite the inputs it cannot infer
- *(ci)* declare the repo in SPEC.md and stop the lockfile gate re-resolving
- *(connect-ts)* retry a call whose write never reached the server
- *(connect-ts)* emit a package Node can actually resolve

### Other

- *(cds)* wire api-bones into CDS with the canonical checks job
- *(deps)* re-lock Cargo.lock against current resolution
- *(release)* api-bones-connect 0.2.2
- *(deps)* re-lock Cargo.lock against current resolution
- *(deps)* refresh Cargo.lock

### Added

- **`api-bones-otel` 0.1.1:** `captureTraceContext()` snapshots active
  OpenTelemetry context for delayed callbacks and stream events, allowing
  explicit injection after ambient async context changes.

## [6.10.0] — 2026-08-01

### Added

- **`api-bones-protos` 0.3.0: `bones.v1.authz`** — a `MethodOptions` extension
  declaring the principal class an RPC admits (`AUTHZ_KIND_SERVICE`,
  `AUTHZ_KIND_USER`, `AUTHZ_KIND_PUBLIC`), with a `reason` that is mandatory for
  public routes. An absent option means deny, so a new RPC is closed before
  anyone remembers to close it.

### Fixed

- **`annotations.proto` is now shipped in `api_bones_protos::files()`.** The file
  existed in the repo but was never exported, so a consumer could not import it
  from the staged include path without vendoring its own copy.

## [6.9.0] — 2026-07-20

### Changed

- **Aligned `opentelemetry` / `opentelemetry_sdk` from `0.24` to `0.32`** to match
  `otel-bootstrap` (the platform's tracing bootstrap). This is a dependency
  alignment, not a public-API change — `inject_current(&mut HeaderMap)` and the
  rest of the `opentelemetry`-feature surface are unchanged.

  **Why it matters:** `opentelemetry` 0.x minors are semver-incompatible, so a
  graph carrying both `0.24` (old api-bones) and `0.32` (otel-bootstrap)
  maintained **two separate task-local `Context::current()` stacks**.
  `otel-bootstrap`'s port/axum spans set the active context in the `0.32` stack,
  while api-bones' `inject_current` read the `0.24` stack — which was empty — so
  **no `traceparent` was injected** on any outbound call whose parent span was
  minted by otel-bootstrap. Client spans (KMS/gRPC ports, connectrpc SDK calls)
  silently produced disconnected root spans instead of linked children. Unifying
  on `0.32` makes both share one context stack, so trace context propagates
  end-to-end across the api-bones ↔ otel-bootstrap boundary.

## [6.8.0] — 2026-07-20

### Added

- **`api-bones-tower`: client-side `TraceContextLayer`** (api-bones-tower 4.5.0),
  behind that crate's new `opentelemetry` feature. A Tower `Layer` / `Service`
  that injects the active W3C trace context (`traceparent` / `tracestate`) into
  every **outbound** request's headers. Because `connectrpc` client transports
  are `tower::Service`s, stacking this layer once on a client transport makes
  every call through that client propagate trace context automatically — no
  per-call `inject_current` boilerplate, and a background task's calls link into
  a trace exactly like a request handler's, as long as the caller runs inside a
  span. Reads `Context::current()` at dispatch and is a transparent no-op when no
  span is active. Complements the existing outbound `propagation::inject_current`
  helper and the server-side context extraction.

The `api-bones` core crate carries no functional change at 6.8.0; the minor bump
mints the workspace release train that publishes `api-bones-tower` 4.5.0.

## [6.7.1] — 2026-07-18

### Fixed

- **`opentelemetry` feature now requires `std`.** The `opentelemetry` crate is
  not `no_std`-compatible; the feature previously omitted the `std` requirement
  present on every other std-only feature (`connect`, `axum`, `utoipa`, ...),
  which broke `no_default_features + alloc + opentelemetry` builds (the exact
  combination `sealwiz-sdk` and `brefwiz-spiffe`'s SDKs use) with an unresolved
  `String` type in `propagation.rs`.

## [6.7.0] — 2026-07-18

### Added

- **`propagation` module** (behind new `opentelemetry` feature) — shared
  `inject_current(&mut HeaderMap)` helper for injecting the active OpenTelemetry
  trace context (W3C `traceparent`/`tracestate`) onto outbound requests, via the
  globally-installed text-map propagator. Replaces the identical hand-rolled
  `HeaderMapInjector` previously duplicated independently in `sealwiz-sdk` and
  `brefwiz-spiffe`'s rust SDKs (platform/0229).

## [6.6.0] — 2026-06-25

### Added

- **`connect::transport` — client transport primitives** (`connect_http_client`,
  `client_tls_config`, `ConnectConfigExt`, `is_caller_rejection`). Scheme-aware
  `HttpClient` construction, a process-wide rustls config built via `OnceLock`
  from the OS root store (honors `SSL_CERT_FILE`/`SSL_CERT_DIR`), brefwiz header
  conventions as builder methods on `ClientConfig`, and a helper that classifies
  `ErrorCode` values as caller-facing rejections vs transport/server failures.
  All symbols re-exported from `api_bones::connect`.

### Changed

- **`connectrpc`** bumped 0.6 → 0.7; `buffa-types` bumped 0.6 → 0.7.
  `connectrpc` dep now explicitly enables `client` and `client-tls` features.
- **`api-bones-test`**: `reqwest` bumped 0.12 → 0.13; `async-nats` bumped 0.48 → 0.49.
- Caret-floor bumps: `chrono` 0.4.45, `http` 1.4.2, `uuid` 1.23.3, `icalendar` 0.17.11.
- `rustls-native-certs` 0.8 added as a dep of the `connect` feature.
- `actions/checkout` v6 → v7 in all GitHub Actions workflows.
- `vitest` 3.x → 4.1.0 in `api-bones-axios`.

## [6.5.1] - 2026-06-04

### Changed

- **`api-bones-test`**: published at 6.5.1 — the crate stayed at 5.0.0 on
  crates.io while depending on api-bones 6 in-repo, leaving consumers pinning
  api-bones =6.x without a resolvable test crate. Version-only change.

## [6.5.0] — 2026-06-02

### Added

- **`connect` module: validation and serialization helpers** — `invalid_field` validation builder, `check_if_match` for conditional processing, `etag` generation, `parse_rfc3339` for timestamp parsing, and `encode_json` for serialization (ADR brefwiz-architecture#226).
- **`connect` module: usage examples and documentation** — Added examples demonstrating the new connect primitives.

### Changed

- Code style formatting alignment via rustfmt.

## [6.4.0] — 2026-06-02

### Added

- **`connect` module: validation and serialization helpers** (ADR brefwiz-architecture#226).
  New utilities for wire protocol helpers: `invalid_field` validation builder, `check_if_match` for conditional processing, `etag` generation, `parse_rfc3339` for timestamp parsing, and `encode_json` for serialization.

## [6.3.1] — 2026-05-31

### Fixed

- **`connect` feature now correctly declares `std` as a dependency.**
  `String`, `format!`, and `ToOwned` are `std`/`alloc` items — the feature was missing the `std` dep, causing `cargo publish` to fail when compiling the tarball without `std`. `no_std` consumers who don't enable `connect` are unaffected.
- **`api-bones-connect` added to `PUBLISHABLE_CRATES` in Makefile.**
  `ci-release-readiness` now packages and verify-compiles `api-bones-connect` alongside other satellite crates, catching publish failures before they reach the release tag.

## [6.3.0] — 2026-05-31

### Added

- **`connect::domain_error` — shared `DomainError → ConnectError` mapper** (ADR-0096).
  New module `api_bones::connect::domain_error` (re-exported from `api_bones::connect`) providing:
  - `DomainErrorKind` — canonical three-variant enum (`NotFound`, `Conflict(String)`, `Internal(String)`)
  - `IntoDomainErrorKind` — trait for service error types to implement
  - `domain_to_connect::<E>` — generic mapper; `Internal` logs via `tracing::error!` before returning a safe `ConnectError::internal("internal error")` — detail never surfaced to callers

  **Migration pattern for service authors:**

  1. Implement `IntoDomainErrorKind` on your service's domain error type:

     ```rust
     use api_bones::connect::{DomainErrorKind, IntoDomainErrorKind};

     impl IntoDomainErrorKind for MyServiceError {
         fn kind(&self) -> DomainErrorKind {
             match self {
                 Self::NotFound => DomainErrorKind::NotFound,
                 Self::Duplicate(msg) => DomainErrorKind::Conflict(msg.clone()),
                 Self::Unexpected(msg) => DomainErrorKind::Internal(msg.clone()),
             }
         }
     }
     ```

  2. Replace hand-rolled mapper functions with `domain_to_connect`:

     ```rust
     use api_bones::connect::domain_to_connect;

     // before:
     fn map_err(e: MyServiceError) -> ConnectError { ... }

     // after:
     store.get(id).await.map_err(|e| domain_to_connect(&e))?;
     ```

  3. Delete per-service mapper functions and their unit tests — coverage is now in `api-bones`.

- **`api-bones-connect` 0.1.0** — new satellite crate re-exporting the full `api_bones::connect` surface.
  Consumers who prefer a dedicated dependency over enabling the `connect` feature flag on `api-bones`:
  ```toml
  api-bones-connect = "0.1"
  ```

### Changed

- **Dependency bumps** (no public API change):
  - `connectrpc` 0.4.2 → 0.6.0
  - `buffa-types` 0.5.2 → 0.6.0
  - `tokio` 1.51.1 → 1.52.3
  - `async-nats` 0.47.0 → 0.48.0
  - `utoipa` 5.4.0 → 5.5.0
  - `serde_json` 1.0.149 → 1.0.150
  - `pin-project` 1.1.11 → 1.1.13
  - `openssl` 0.10.79 → 0.10.80
  - `actions/checkout` v4 → v6

## [6.2.0] — 2026-05-20

### Added

- **`api-bones-protos` 0.2.0 — `bones.v1.errors` MethodOptions extension.**
  New proto file `proto/bones/v1/annotations.proto` defining a `repeated string errors` extension on `google.protobuf.MethodOptions` at field number 5102347. Lets each RPC declare its error variants on the wire so SDK generators can emit typed error surfaces:

  ```proto
  rpc Login(LoginRequest) returns (LoginResponse) {
    option (bones.v1.errors) = "INVALID_CREDENTIALS";
    option (bones.v1.errors) = "ACCOUNT_LOCKED";
  }
  ```

## [6.1.0] — 2026-05-19

### Added

- **`connect` feature** — proto adapter primitives for Connect RPC services (ADR-0096).
  Enable with `features = ["connect"]`. Provides:
  - `chrono_to_timestamp` / `chrono_opt_to_timestamp` — `DateTime<Utc>` → `google.protobuf.Timestamp`
  - `parse_uuid(s, field)` — UUID parsing with field attribution in `ConnectError`
  - `build_page` / `build_offset_page` / `OffsetPage` — offset pagination newtype with private constructor (compile-time enforcement that `build_page` is the only entry point)
  - `ConnectOptionExt` — sealed extension trait on `Result<Option<T>, E>` for ergonomic `or_not_found` shaping
  - Zero cost for non-connect consumers — all deps are optional behind the feature flag.

## [6.0.0] — 2026-05-16

### Breaking

- **`FilterEntry.operator: String` → `FilterEntry.op: FilterOp`** (`src/query.rs`). The Rust crate now matches the proto-side discipline (`bones.v1.FilterOp` in `proto/bones/v1/queries.proto`) — operator is a closed enum, not a free string. Per-service operator dialects ("eq" vs "equal" vs "==") can no longer drift.

  Migration:
  ```rust
  // 5.x:
  FilterEntry::new("status", "eq", "active")
  entry.operator == "eq"

  // 6.0:
  use api_bones::FilterOp;
  FilterEntry::new("status", FilterOp::Eq, "active")
  entry.op == FilterOp::Eq
  ```

  JSON field name also changes: `operator` → `op`. Downstream consumers serializing `FilterParams` need to update their persisted documents / API contracts. `FilterOp` serializes as snake_case (`eq`, `neq`, `gt`, `gte`, `lt`, `lte`, `in`, `not_in`, `contains`, `starts_with`, `ends_with`, `exists`, `not_exists`).

### Added

- **`FilterOp` enum** re-exported from the crate root. 13 variants covering eq/neq, ordered comparisons (gt/gte/lt/lte), membership (in/not_in), substring matching (contains/starts_with/ends_with), and presence checks (exists/not_exists).
- **`proto/bones/v1/queries.proto`** — canonical proto shapes for sort + filter + search. Mirror of the Rust types, with `FilterOp` as a closed proto enum. Companion to the earlier `pagination.proto`, `errors.proto`, and `ratelimit.proto` shapes.

## [5.0.0] — 2026-04-30

### Breaking

- **`auth` module removed** (`src/auth.rs`): `ApiKeyCredentials`, `AuthScheme`, `AuthorizationHeader`, `BasicCredentials`, `BearerToken`, `OAuth2Token`, `ParseAuthorizationError`, `ParsePermissionError`, `ParseScopeError`, `Permission`, `Scope` no longer re-exported from the crate root. Migrate to `service_kit::auth` or `socle::AuthProvider`.
- **`org_context` module removed** (`src/org_context.rs`): `Attestation`, `AttestationKind`, `OrganizationContext`, `Role`, `RoleBinding`, `RoleScope` no longer re-exported from the crate root. These types now live in `service_kit` / `socle`.
- **`axum_extractors` module removed** (`src/axum_extractors.rs`): `Authorization` extractor deleted. Use the `Authorization` type from your framework's auth middleware instead.
- **`auth` feature removed** from `Cargo.toml`. Remove it from your dependency declaration.
- **`api-bones-test`**: `FakeOrgContext` builder removed. Build `OrganizationContext` directly from `service_kit` / `socle` test helpers.

## [4.7.0] — 2026-04-28

### Added

- **`DeviceLease` / `DeviceLeaseKind`** — rate-limit lease contract for `PrincipalKind::Device`
  principals. `distributed-ratelimit` can now implement the `Device` floor in
  `PrincipalKindPolicy` without re-deriving semantics. `DeviceLease::refresh_secs` is
  clamped to 3 600 s (1 h hard cap, consistent with platform ADR 0012).

## [4.6.0] — 2026-04-27

### Changed

- **`api-bones-test`**: bump `axum-test` from 17 → 20 (public dep under `axum` feature).
- **`api-bones-test`**: bump `testcontainers` from 0.23 → 0.27 (public dep under `nats` feature).

## [4.5.1] — 2026-04-25

### Fixed

- **`api-bones-test`**: `FakeOrgContext::for_principal` now derives `org_id` from `org_path.last()` (the acting / leaf org) instead of `org_path.first()` (the root). Passing a multi-level path previously produced a context where `org_id` was the root org, inconsistent with how `OrganizationContext` is used across the platform.

## [4.5.0] — 2026-04-25

### Added

- **`HasId` trait** — transport-agnostic `trait HasId { type Id: Display; fn id(&self) -> &Self::Id; }`
  for composing helpers (e.g. `created_under`) without coupling DTOs to HTTP paths.
- **`api-bones-test`** — new workspace member crate providing test-ergonomics for api-bones
  consumers: builder helpers (`FakeApiResponse`, `FakePaginated`, `FakeProblem`,
  `FakePrincipal`, `FakeOrgContext`, `FakeETag`), axum `TestServer` wrapper with envelope
  assertions, reqwest assertion helpers, and a `JetStream` `AuditCapture` fixture.

## [4.4.0] — 2026-04-25

### Added

- **`api-bones-sdk-gen`** — new crate (CLI) for generating Brefwiz Rust + TypeScript SDKs
  with default-on `ApiResponse` envelope handling.
- **`api-bones-sdk-gen`: `rewrite_envelope_types`** post-processing step rewrites
  `AxiosPromise<XxxResponse>` → `AxiosPromise<XxxResponseData>` in generated `api.ts` so
  `resp.data` is statically typed as the unwrapped payload after the axios interceptor runs.
- **`api-bones-progenitor`** — envelope-stripping `ClientHooks` for progenitor-generated
  Rust SDKs.

### Changed

- All satellite crates (`api-bones-tower`, `api-bones-reqwest`, `api-bones-progenitor`,
  `api-bones-sdk-gen`) aligned to the workspace version (`4.4.0`).

## [4.3.0] - 2026-04-24

### Added

- **`PrincipalKind::Device`** — hardware-bound identity variant for IoT devices,
  edge nodes, and TPM/Secure-Enclave-backed principals. Distinct from `Service`
  because identity is pinned to physical hardware, not to a deployed software
  service.
- **`PrincipalKind::Agent`** — first-class variant for autonomous AI / automation
  principals (LLM agents, scheduled bots). Distinct from `Service` so credential
  policy can apply agent-specific floors (shorter TTLs, smaller scope).
- **`Principal::device(uuid: Uuid)`** — constructor mirroring `human()` with the
  same anti-PII guarantee (UUID-only, no labels or serial numbers in audit
  output). Requires `uuid` feature.
- **`Principal::agent(id: &'static str)`** — constructor mirroring `system()`
  for stable, named agent roles.
- Both new variants are wired into the `arbitrary` and `proptest` `Arbitrary`
  impls for `PrincipalKind`.

These additions are non-breaking: `PrincipalKind` is `#[non_exhaustive]`.
Required by `quorumauth` to distinguish hardware-bound and AI-agent principals
in its credential-policy floor.

## [4.2.1] - 2026-04-24

### Fixed

- **`api-bones-progenitor`**: `unwrap_api_response_envelope` now follows `$ref` pointers to
  component schemas when rewriting response schemas. Previously only inline envelope schemas
  were unwrapped; services whose OpenAPI spec uses `$ref: "#/components/schemas/ApiResponse_*"`
  (the common utoipa output) got no schema rewrite, causing progenitor to generate types that
  still expected the full envelope while the HTTP hook sent only the stripped `data` payload —
  resulting in deserialization failures at runtime.

## [4.2.0] - 2026-04-24

### Added

- **`api-bones-progenitor`** (new crate, `0.1.0`): `SdkBuilder` build-time helper for
  [progenitor](https://github.com/oxidecomputer/progenitor)-based Rust SDKs. Handles OpenAPI
  3.1 → 3.0.3 downgrade, nullable-array normalisation, `ApiResponse<T>` envelope schema
  unwrap, and transparent HTTP-level envelope stripping via an injected `ClientHooks::exec`
  override. A service's entire `build.rs` collapses to five lines.
- **`@brefwiz/api-bones-axios`** (new npm package, `0.1.0`): transport-agnostic Axios
  interceptor for TypeScript SDKs. `addEnvelopeUnwrapInterceptor(instance)` strips the
  `ApiResponse<T>` envelope and stashes `meta` / `links` on `response.config` for retrieval
  via `getEnvelopeMeta()` / `getEnvelopeLinks()`. Published to GitHub Packages.
- **`api-bones-sdk-gen`** (new binary crate, `0.1.0`): CLI that generates complete Rust +
  TypeScript SDK trees with default-on envelope handling. Subcommands: `schema`, `rust`, `ts`,
  `all`, `makefile`. Installed in the `shared-ci-workflows` CI image; services include
  `api-bones-sdk.mk` to get `codegen-all` with zero per-service wiring.

## [4.1.0] - 2026-04-24

### Added

- `ApiResponse<T>` now implements `Deref<Target = T>`, giving transparent method and
  field access on the payload without going through `.data` (`response.len()`,
  `response.name`, etc.).
- `ApiResponse::into_inner(self) -> T` — consume the envelope and return the payload,
  discarding metadata. Follows the std convention used by `Mutex`, `RefCell`, and
  `BufReader`.

## [4.0.2] - 2026-04-23

### Security

- Bumped transitive dependency `rand 0.9.2 → 0.9.4` (RUSTSEC-2026-0097 / GHSA-cq8v-f236-94qc):
  unsound aliased mutable reference when a custom logger calls `rand::rng()` during reseeding.
  This crate's own code was not affected (rand is only used via the optional `fake` feature and
  dev-dependencies); the lock-file pin eliminates the vulnerable version entirely.

### Changed

- CI: weekly scheduled run added for security audit and Dependabot allowlist review.

## [4.0.1] - 2026-04-21

### Changed

- Upgraded optional dependencies: `rand 0.9 → 0.10`, `hmac 0.12 → 0.13`, `fake 3 → 5`,
  `sha2 0.10 → 0.11`, `validator 0.18 → 0.20`, `uuid 1.11 → 1.23`,
  `reqwest 0.12 → 0.13` (in `api-bones-reqwest`). All are internal to optional feature
  flags and not exposed in the public API.
- CI: Dependabot enabled for Cargo and GitHub Actions.
- CI: CodeQL scanning workflow added with false-positive suppression config.
- CI: Workflow permissions hardened (`contents: read` default; `tag.yml` minimal grant).

### Fixed

- CI workflow permissions were overly broad (no explicit `permissions:` block). Now
  locked to least privilege per job.

## [4.0.0] - 2026-04-20

### BREAKING CHANGE

- Removed `impl FromRequestParts for OrgId`. The bare axum extractor allowed tenant-confusion — a client holding a valid token for org A could send `X-Org-Id: <org B>` and land at a handler that wrote to org B with org A's principal. Handlers must take `OrganizationContext` exclusively, which reconciles token claims, the `X-Org-Id` header, and any path parameter (see ADR platform/0015).

### Added

- `OrgId::try_from_headers(&http::HeaderMap) -> Result<OrgId, OrgIdHeaderError>` (feature `http`) — non-extractor parser for callers without an `AuthLayer` (webhook verifiers, out-of-band tooling).
- `OrgIdHeaderError` with `Missing`, `NotUtf8`, `Invalid` variants.
- `examples/header_parser.rs` demonstrating the sanctioned non-axum usage.

### Migration

```rust
// Before (rejected — tenant-confusion loophole):
async fn handler(org_id: OrgId) { /* writes to org_id without reconciling auth */ }

// After:
async fn handler(ctx: OrganizationContext) {
    let org_id = ctx.org_id;
    // ctx also carries the authenticated Principal, RequestId, roles, and attestation.
}
```

## [3.1.0] - 2026-04-19

### Added

- `Principal::org_path_display() -> String` — returns the org ancestry path as a
  comma-separated UUID string (`""` for platform-internal actors). Gated behind the
  `uuid` feature. Canonical formatter for the `enduser.org_path` OTEL span attribute
  (platform/0010).

## [3.0.0] - 2026-04-19

### Added

- `PrincipalId(Cow<'static, str>)` — identity string newtype extracted from `Principal`.
- `PrincipalKind` — `User | Service | System` enum on `Principal`.
- `Principal.org_path: Vec<OrgId>` — org ancestry carried on the principal (requires `uuid` feature).
- `RoleScope` — `Self_ | Subtree | Specific(OrgId)` scoping for role bindings.
- `RoleBinding { role: Role, scope: RoleScope }` — scope-aware role assignment.
- `OrgPath(Vec<OrgId>)` — `X-Org-Path` header newtype with `HeaderId`, `FromStr`, and axum extractor.
- `OrganizationContext.org_path: Vec<OrgId>` + `with_org_path` builder.
- `ErrorCode::OrgOutsideSubtree`, `AncestorRequired`, `CrossSubtreeAccess` — new 403 variants.

### Changed

- **BREAKING** `Principal` is now `struct { id: PrincipalId, kind: PrincipalKind, org_path: Vec<OrgId> }` (was a `Cow<str>` newtype). Serde wire format changed.
- **BREAKING** `Principal::system()` is no longer `const` (contains `Vec`).
- **BREAKING** `OrganizationContext.roles` is now `Vec<RoleBinding>` (was `Vec<Role>`).

### Removed

- **BREAKING** `Principal::from_owned(String)` moved to `PrincipalId::from_owned`.

## [2.3.1] - 2026-04-19

### Added

- `Principal::from_owned(String) -> Self` — construct a principal from a runtime-owned
  string for database round-trips. Accepts any string without UUID validation. Use only for
  deserialization; prefer `Principal::human` / `Principal::system` for new actors.

## [2.3.0] - 2026-04-18

### Added

- `OrgId` — UUID v4 tenant identifier newtype, propagated via the `X-Org-Id` HTTP header.
  Implements `HeaderId`, `FromStr`, `Display`, `From<Uuid>`, axum `FromRequestParts`
  (behind the `axum` feature), and serde. Requires the `uuid` feature.
- `OrganizationContext` — cross-cutting platform context bundle carrying `OrgId`,
  `Principal`, `RequestId`, `Vec<Role>`, and `Option<Attestation>` in a single
  cheap-to-clone struct. Constructor: `OrganizationContext::new(org_id, principal,
  request_id)`. Builder methods: `with_roles`, `with_attestation`. Serde derives gated on
  the `serde` feature.
- `Role(Arc<str>)` — token-neutral role label newtype. No permission semantics in
  api-bones; permission evaluation belongs to consumer auth layers.
- `Attestation { kind: AttestationKind, raw: Vec<u8> }` — opaque credential payload with
  kind tag. Downstream auth crates decode the raw bytes per kind.
- `AttestationKind` — `#[non_exhaustive]` enum: `Biscuit`, `Jwt`, `ApiKey`, `Mtls`.

## [2.2.1] - 2026-04-18

### Added

- `Principal::from_stored(String) -> Principal` — reconstruct a `Principal` from a
  previously persisted string (database column, serialised message). Accepts both UUID
  and system-name formats without validation, since the value was already validated at
  write time. Use on read paths only; prefer `human` or `system` for new principals.

## [2.2.0] - 2026-04-18

### Added

- `Principal::human(uuid: Uuid) -> Principal` — UUID-typed constructor for human/operator
  actors. Requires the `uuid` feature (default). Prevents PII (emails, display names) from
  entering audit logs and OTEL spans.
- `Principal::try_parse(&str) -> Result<Principal, PrincipalParseError>` — parses any
  valid UUID text form; rejects arbitrary strings, emails, and empty input.
- `PrincipalParseError` — error type returned by `try_parse`; exposes the offending input
  string. Implements `Display` and `std::error::Error`.
- `ResolvedPrincipal { id: Principal, display_name: Option<String> }` — read-path display
  helper that pairs an opaque `Principal` with an optional name resolved at read time by
  the identity service. Never persisted. Implements `Display` fallback to UUID, serde
  (skips `display_name` when `None`), and `From<Principal>`.

### Changed (BREAKING)

- `Principal::new(impl Into<String>)` **removed**. Passing arbitrary strings is a
  GDPR/PII violation (see issue #204). Migrate:
  - Human actors: `Principal::human(uuid)` or `Principal::try_parse(uuid_str)?`
  - System actors: `Principal::system("my-service.worker")` (unchanged)
- `fake` / `arbitrary` / `proptest` impls for `Principal` now generate UUID-backed values
  instead of random strings.

### Changed

- CI: migrated to reusable shared workflow.

## [2.1.0] - 2026-04-16

### Added

- `audit::Principal` — canonical actor-identity newtype (`Cow<'static, str>`-backed).
  - `Principal::new(impl Into<String>)` for end-user/operator IDs.
  - `Principal::system(&'static str)` — `const`, infallible, zero-alloc for autonomous actors.
  - `as_str`, `Display`, non-redacting `Debug`, `Eq`, `Hash`, `Clone`.
  - Feature-gated integrations: `serde` (transparent string), `utoipa`, `schemars`,
    `arbitrary`, `proptest`.
- Re-export: `api_bones::Principal`.

### Changed (BREAKING)

- `AuditInfo::created_by` and `AuditInfo::updated_by` are now non-optional
  `Principal` fields (previously `Option<String>`). System processes are still
  actors and must declare themselves via `Principal::system`.
- `AuditInfo::new(created_at, updated_at, created_by: Principal, updated_by: Principal)`.
- `AuditInfo::now(created_by: Principal)` — `updated_by` now initialized to a
  clone of `created_by` rather than `None`.
- `AuditInfo::touch(&mut self, updated_by: Principal)` — no longer accepts
  `Option`.

### Migration

Downstream crates that previously passed `Option<String>` must migrate to
`Principal`:

```rust
// Before
AuditInfo::now(Some("alice".to_string()));
audit.touch(None);

// After
use api_bones::Principal;
AuditInfo::now(Principal::new("alice"));
audit.touch(Principal::system("my-service.cleanup"));
```

## [2.0.3] - 2026-04-10

### Added

- `api-bones-tower`: optional `uuid` and `chrono` feature passthroughs for parity with `api-bones-reqwest`
- `api-bones-tower`, `api-bones-reqwest`: rustdoc feature tables documenting default and optional `api-bones` features

### Changed

- `api-bones-tower`, `api-bones-reqwest`: versions aligned to `2.0.3`

## [2.0.2] - 2026-04-10

### Fixed

- `ApiError::causes` annotated with `#[schema(value_type = Vec<Object>)]` to prevent infinite recursion in utoipa schema generation (`causes: Vec<Self>` caused a stack overflow when any crate called `OpenApi::openapi()` with `ApiError` in its components)

## [2.0.1] - 2026-04-10

### Fixed

- CI: publish pipeline now correctly publishes all workspace crates (`api-bones-tower`, `api-bones-reqwest`)
- `api-bones-tower` version aligned to `2.0.1` (was incorrectly left at `0.1.0`)

## [2.0.0] - 2026-04-09

### Breaking Changes

- **`response::Links` removed** — use `links::Links` everywhere. `links::Links` is `Vec<Link>`-backed and supports arbitrary `rel` types; the old 3-field struct is gone.
- **`models::ErrorResponse` removed** — use `ApiError` directly for all error responses.
- **`reqwest` feature removed from main crate** — `ApiError::from_response` moved to the new `api-bones-reqwest` satellite crate.
- **`RequestIdParseError` renamed to `RequestIdError`** — now an enum with meaningful variants.

### Added

- **`api-bones-tower`** satellite crate — Tower `RequestIdLayer` and `ProblemJsonLayer` extracted from main crate; main crate is now pure types.
- **`api-bones-reqwest`** satellite crate — reqwest client extensions (`RequestBuilderExt`, `ResponseExt`) extracted from main crate.
- **`HeaderId` trait** — shared abstraction over `RequestId`, `CorrelationId`, `IdempotencyKey` HTTP header newtypes (`as_str()`, `header_name()`).
- **`TryFrom<StatusCode> for ErrorCode`** — 4xx/5xx status codes now convert back to their canonical `ErrorCode`.
- **`QueryBuilder`** — typed query parameter builder with `.set()`, `.set_opt()`, `.extend_from_struct<T: Serialize>()`, `.merge_into_url()`.
- **Fallible constructors** for all constrained param types: `PaginationParams::new()`, `CursorPaginationParams::new()`, `KeysetPaginationParams::new()`, `SearchParams::new()` — enforce constraints without the `validator` feature.
- **`FromRequestParts`** implemented directly on core types (`PaginationParams`, `SortParams`, `IfMatch`, `IfNoneMatch`) when `axum` feature is enabled — no wrapper newtypes needed.
- **`ETag::parse_list()`** — parse comma-separated `If-Match`/`If-None-Match` header values.
- **Feature powerset CI** via `cargo-hack` — all feature combinations tested.
- New runnable examples: `auth_flow`, `bulk_envelope`, `cursor_hmac`, `error_construction`, `cache_control`, `etag_conditional`, `range_headers`, `trace_context`, `axum_core_extractors`, `query_builder`.

### Changed

- `api-bones-tower` and `api-bones-reqwest` version aligned with main crate (`2.0.0`).
- `api-bones-tower` adds optional `uuid` and `chrono` feature passthroughs.
- `PaginationParams` fields use `#[serde(default)]` matching the rest of the query param types.
- `CorrelationId` redundant constructors (`new_random`, `new_id`) removed — keep only `new_uuid()`.
- `ErrorTypeMode` std-only limitation (`error_type_mode()`, `set_error_type_mode()`) documented explicitly.

### Removed

- `models::ErrorResponse` (use `ApiError`)
- `response::Links` (use `links::Links`)
- `reqwest` feature from main crate (moved to `api-bones-reqwest`)
- `tower` feature from main crate (moved to `api-bones-tower`)
- `CorrelationId::new_random()`, `CorrelationId::new_id()` (redundant)

## [1.10.0] - 2026-04-09

### Added

- 12 new `ErrorCode` variants rounding out common HTTP error codes (#82):
  - `MethodNotAllowed` (405), `NotAcceptable` (406), `RequestTimeout` (408)
  - `Gone` (410), `PreconditionFailed` (412), `PayloadTooLarge` (413)
  - `UnsupportedMediaType` (415), `PreconditionRequired` (428)
  - `RequestHeaderFieldsTooLarge` (431), `NotImplemented` (501)
  - `BadGateway` (502), `GatewayTimeout` (504)
- Each variant wired through `status_code()`, `title()`, `urn_slug()`, and `from_type_uri()` roundtrip

## [1.9.0] - 2026-04-09

### Added

- **Axum extractors** (`axum` feature) — `FromRequestParts` impls removing the need for downstream newtype wrappers:
  - `PaginationParams` and `CursorPaginationParams` — parse query string and run `validator` range checks (limit 1..=100)
  - `SortParams` — parse `sort_by` / `direction` query params
  - `IfMatch` and `IfNoneMatch` — parse the matching conditional request headers, including the `*` wildcard and comma-separated tag lists
  - All rejections are `ApiError::bad_request`, so consumers get Problem+JSON bodies for free
- **`ETag` wire-format parsing** (`http` feature):
  - `impl FromStr for ETag` — accepts `"v1"` / `W/"v1"`, rejects unquoted, empty, or malformed input
  - `ETag::parse_list(&str)` — handles comma-separated header values (e.g. `If-Match: "a", W/"b"`)
  - `ParseETagError` enum with `Display` + `std::error::Error`
- **Structured rate-limit metadata on `ApiError`**:
  - `ApiError::with_rate_limit(RateLimitInfo)` — attaches quota data to any error
  - `ApiError::rate_limited_with(RateLimitInfo)` — 429 constructor that derives `detail` from `retry_after`
  - New optional `rate_limit` field serializes inline on `ApiError` and propagates to `ProblemJson` as the `rate_limit` extension member
- Runnable example `axum_extractors_and_ratelimit` demonstrating the new extractors and structured 429 bodies

## [1.8.0] - 2026-04-08

### Added

- `ProblemJson` — RFC 7807 / 9457 wire-format response type with flat extension members
  - Fields: `type`, `title`, `status`, `detail`, `instance`, `extensions` (flattened `HashMap`)
  - `ProblemJson::new(type, title, status, detail)` constructor
  - `ProblemJson::with_instance(uri)` builder method
  - `ProblemJson::extend(key, value)` for inserting extension members (e.g. `trace_id`)
  - `From<ApiError> for ProblemJson` — converts `request_id` → `instance`, `errors` → extension
  - `IntoResponse` for `ProblemJson` (requires `axum` feature) with `application/problem+json` Content-Type
  - `utoipa::ToSchema` and `schemars::JsonSchema` derives (requires respective features)
  - `problem_json` runnable example

## [1.7.0] - 2026-04-08

### Fixed

- `ErrorCode` utoipa schema now emits the actual wire format (`urn:api-bones:error:*` strings) instead of Rust variant names, fixing SDK client deserialization of error responses

## [1.6.0] - 2026-04-06

### Added

- `schemars` support: `JsonSchema` derive on all public types
- Runnable usage examples for axum, pagination, and health checks
- Comprehensive per-type example files
- Doc-tests on all public items

### Changed

- Renamed crate from `shared-types` to `api-bones`

### Fixed

- `ErrorTypeMode` now uses `RwLock` instead of `OnceLock` for test safety
- CI: correct crate name in publish summary
- CI: add Forgejo cargo registry configuration

## [1.5.0] - 2026-04-06

### Added

- `Slug` validated newtype for URL-friendly identifiers
- `source()` chaining for `ApiError` and `ValidationError` implementations
- `no_std` support behind feature flags

## [1.4.0] - 2026-04-04

### Added

- `SortParams`, `FilterParams`, and `SearchParams` query types
- Generic `ApiResponse<T>` envelope with metadata
- HATEOAS `Link` and `Links` types
- `RateLimitInfo` type for rate limit metadata
- `ETag` and conditional request types (RFC 7232)
- `arbitrary` and `proptest` feature flags
- `BulkRequest`, `BulkResponse`, and `BulkItemResult` types
- `AuditInfo` struct for resource audit metadata with arbitrary/proptest support
- `fake` crate integration for test fixture generation
- Typestate builder patterns for `ApiError`, `HealthCheck`, `ReadinessResponse`
- `CursorPaginationParams` and usage guidance

### Fixed

- Restored `lib.rs` modules and synced `Cargo.toml` after bulk types addition

## [1.3.1] - 2026-04-04

### Fixed

- Removed duplicate page-based pagination types

### Changed

- Pinned Rust toolchain to 1.94
- Removed Gherkin feature file from shared-types

## [1.3.0] - 2026-04-04

### Added

- Flat `PaginatedResponse` and validated `PaginationParams`

## [1.2.0] - 2026-03-25

## [1.1.0] - 2026-03-25

### Added

- iCalendar RFC 5545 support as optional `calendar` feature

## [1.0.0] - 2026-03-14

### Added

- Initial release with core API types: `ApiError`, `ValidationError`, `HealthCheck`, `ReadinessResponse`, `PaginationParams`

[Unreleased]: https://github.com/brefwiz/api-bones/compare/v4.0.0...HEAD
[4.0.0]: https://github.com/brefwiz/api-bones/compare/v3.1.0...v4.0.0
[3.1.0]: https://github.com/brefwiz/api-bones/compare/v3.0.0...v3.1.0
[3.0.0]: https://github.com/brefwiz/api-bones/compare/v2.0.0...v3.0.0
[2.0.0]: https://github.com/brefwiz/api-bones/compare/v1.10.0...v2.0.0
[1.10.0]: https://github.com/brefwiz/api-bones/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/brefwiz/api-bones/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/brefwiz/api-bones/compare/v1.7.0...v1.8.0
[1.7.0]: https://github.com/brefwiz/api-bones/compare/v1.6.0...v1.7.0
[1.6.0]: https://github.com/brefwiz/api-bones/compare/v1.5.0...v1.6.0
[1.5.0]: https://github.com/brefwiz/api-bones/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/brefwiz/api-bones/compare/v1.3.1...v1.4.0
[1.3.1]: https://github.com/brefwiz/api-bones/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/brefwiz/api-bones/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/brefwiz/api-bones/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/brefwiz/api-bones/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/brefwiz/api-bones/releases/tag/v1.0.0

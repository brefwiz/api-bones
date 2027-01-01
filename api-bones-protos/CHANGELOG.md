# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.16.15] - 2027-01-01

### Added

- *(annotations)* give DefaultRole an audience and mark relay-only groups

## [0.16.14] - 2026-12-30

### Added

- *(sdk)* opt-in source refusal and sensitive relayed credential header

## [0.16.13] - 2026-12-30

### Added

- *(protos)* add the organization-administrators capability audience

## [0.16.12] - 2026-12-30

### Added

- *(protos)* add purchaser and organization-people audiences and PlanRequirement

## [0.16.11] - 2026-12-30

### Added

- *(automation)* a product marks the read that checks a subject kind

## [0.16.10] - 2026-12-25

### Added

- *(automation)* an automation declares the records it is a procedure for

## [0.16.9] - 2026-12-24

### Added

- *(annotations)* let DefaultRole include roles and consume groups

## [0.16.8] - 2026-12-24

### Added

- *(annotations)* let an entity resolver look saved values up

## [0.16.7] - 2026-12-20

### Added

- *(protos)* let an RPC admit a person relayed by the permission's owner

## [0.16.6] - 2026-12-16

### Other

- Merge pull request 'feat(protos): add agent disclosure options and the additive MCP hint' (#432) from feat/mcp-additive-and-personal-data into rc

## [0.16.5] - 2026-12-16

### Added

- *(connect)* browser public_write transport over the Rust proof core

## [0.16.4] - 2026-12-16

### Added

- public-write proof client in the Rust core

## [0.16.3] - 2026-12-14

### Added

- *(protos)* platform-operators capability audience

## [0.16.2] - 2026-12-13

### Added

- *(protos)* add AuthzRule.admits

## [0.16.1] - 2026-12-13

### Added

- *(protos)* add the bones.v1.translatable field option

## [0.16.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] generate host query, peer openers, bins, static and root exports, and error code readers

## [0.15.3] - 2026-12-08

### Added

- *(connect)* add the api-bones-connect-l2 library surface (#374 W1)

## [0.15.2] - 2026-12-08

### Added

- *(protos)* add the bones.v1.default_roles service option

## [0.15.1] - 2026-12-08

### Added

- *(protos)* consumer-enforced product permission options

## [0.15.0] - 2026-12-07

### Added

- *(sdk)* [**breaking**] answer proto from hosts, pin dialed servers, read errors typed

## [0.14.0] - 2026-12-06

### Added

- *(sdk)* [**breaking**] redaction, peer policy, pinned peers, baggage and Node call routing in the Rust core

## [0.13.0] - 2026-12-04

### Added

- *(sdk)* [**breaking**] client identity, host interfaces, oneof wrappers and the page-bridge lane

## [0.12.0] - 2026-12-03

### Added

- *(sdk-testkit)* [**breaking**] TypeScript lane over a unix socket; publish testkit and call-gen privately

## [0.11.2] - 2026-12-01

### Added

- *(protos)* add bones.v1.PostalAddress, StructuredDataFragment and StructuredEvent

## [0.11.1] - 2026-12-01

### Added

- *(i18n)* bones.v1.docs_public method option and the canonical @state catalog

## [0.11.0] - 2026-11-28

### Added

- *(protos)* ServiceOptions declares invitation reference namespaces

### Breaking changes merged after the version was prepared

- feat(sdk)!: polyglot SDK foundation with TypeScript, Kotlin and Swift wrappers (epic #242 stage 1)
- feat(batch)!: fixed 768 KiB request limit and explicit batches of message items

## [0.10.0] - 2026-11-27

### Added

- *(sdk)* [**breaking**] the Rust core owns Retry-After and per-call prefetch; the test service scripts failing, counted expiry and widget parts

## [0.9.2] - 2026-11-21

### Added

- *(protos)* bones.v1.error_args declares an error code's typed arguments

## [0.9.1] - 2026-11-21

### Added

- *(protos)* bones.v1.output_only marks an enum value a request may not set

## [0.9.0] - 2026-11-20

### Added

- feat!(protos,error): typed ErrorArg args on ErrorInfo/ValidationFailure; problem+json error_info

### Breaking changes merged after the version was prepared

- feat!(protos,error): typed ErrorArg args on ErrorInfo/ValidationFailure; problem+json error_info

## [0.8.13] - 2026-11-20

### Added

- *(proto)* AttributeDimension carries a label

## [0.8.12] - 2026-11-20

### Added

- *(protos)* bones.v1 value format and field reference options

## [0.8.11] - 2026-11-16

### Fixed

- *(protos)* classify every PageResponse and OffsetPageResponse field

## [0.8.10] - 2026-11-16

### Added

- *(protos)* a relay-only capability audience

## [0.8.9] - 2026-11-15

### Added

- *(protos)* a contract flags a provided capability as one whose holders approve a class of action

## [0.8.8] - 2026-11-15

### Added

- *(protos)* a keyed write is scoped to its principal, embeds no second key, and a body-less one has no conflict

## [0.8.7] - 2026-11-15

### Added

- *(protos)* a keyed write declares its idempotency key, single and batch alike

## [0.8.6] - 2026-11-13

### Added

- *(batch,nested-write)* an existing record is an item's own refusal; a nested write may name a sibling service's method

## [0.8.5] - 2026-11-13

### Added

- *(automation)* nested_write_of children are the named write's child, never on a read

## [0.8.4] - 2026-11-12

### Added

- *(batch_of)* a batch keeps its single's idempotency level; write batches and the aborted item outcome

## [0.8.3] - 2026-11-12

### Added

- *(annotations)* a broker scope can be implied by a capability

## [0.8.2] - 2026-11-11

### Added

- *(bones)* declare delegation template types in provider contracts

## [0.8.1] - 2026-11-08

### Added

- *(protos)* add bones.v1.nested_write_of for atomic nested child writes

## [0.8.0] - 2026-11-05

### Fixed

- *(protos)* [**breaking**] TextConstraints.max_length carries explicit presence

### Breaking changes merged after the version was prepared

- fix(protos)!: TextConstraints.max_length carries explicit presence
- fix(protos)!: TextConstraints.max_length carries explicit presence

## [0.7.0] - 2026-11-05

### Fixed

- *(protos)* [**breaking**] prefix bones.v1 Total.Kind values with KIND_

### Changed

- **BREAKING** Rename `bones.v1.Total.Kind.ESTIMATE` to `KIND_ESTIMATE` and `EXACT` to `KIND_EXACT` for Buf enum lint compatibility. Proto3 JSON names and generated identifiers change; wire numbers 1 and 2 remain unchanged.

### Breaking changes merged after the version was prepared

- fix(protos)!: prefix bones.v1 Total.Kind values with KIND_

## [0.6.9] - 2026-11-05

### Added

- platform pagination, safe batch providers and typed fields

## [0.6.8] - 2026-11-05

### Added

- *(automation)* check a product's declarations without its identity

## [0.6.7] - 2026-11-04

### Added

- *(automation)* validate documents against admitted manifests

## [0.6.6] - 2026-11-02

### Added

- *(protos)* instance_of and defaulted_from options for overridable defaults

## [0.6.5] - 2026-11-01

### Added

- *(stream)* move the StreamControl codec into api-bones-stream; Checkpoint carries its epoch

## [0.6.4] - 2026-10-31

### Added

- *(protos)* add bones.v1.StreamControl, the stream-control constants and the control-only frame codec

## [0.6.3] - 2026-10-26

### Added

- *(protos)* meaning field option beside the classification option

## [0.6.2] - 2026-10-23

### Added

- *(protos)* bones.v1.batch_of names the method a batch RPC batches

## [0.6.1] - 2026-10-18

### Other

- *(protos)* admit topic event scope in provided_broker_scopes

## [0.6.0] - 2026-10-17

### Added

- *(automation)* [**breaking**] manifest compiler, DSSE signature and policy schema refusal

### Breaking changes merged after the version was prepared

- feat(automation)!: manifest compiler, DSSE signature and policy schema refusal

## [0.5.2] - 2026-10-17

### Added

- *(protos)* the served declaration reference and an in-repository declaration digest

### Added

- *(protos)* `AutomationSurfaceRef`, the declaration digest a product serves; `declaration_digest` is restated over the declaring sources in the product's repository, with golden vectors shipped in the crate under `testdata/declaration-digest/`

## [0.5.1] - 2026-10-17

### Added

- *(protos)* automation surface declaration options and the signed manifest contract

## [0.5.0] - 2026-10-09

### Added

- *(bones)* [**breaking**] resource and call_shape options; call shape leaves McpProjection

### Added

- *(protos)* `resource` message option and `call_shape` method option with the `CallShape` enum
- *(protos)* vendor `google/api/field_behavior.proto` alongside the bones protos

### Changed

- **BREAKING** *(protos)* `McpProjection.shape` and the `McpShape` enum are removed (field 1 and name `shape` reserved); the call shape moves to the `bones.v1.call_shape` method option, which every projection reads. `McpProjection` keeps only `title`.

### Breaking changes merged after the version was prepared

- feat(bones)!: resource and call_shape options; call shape leaves McpProjection
- feat(bones)!: resource and call_shape options; call shape leaves McpProjection

## [0.4.9] - 2026-10-09

### Added

- *(bones)* attribute dimensions, attr field option and mcp method option
- *(connect)* carry the emitted error code through ErrorInfo and the SDK error text

### Fixed

- *(connect)* drop the version from ErrorInfo, reject malformed details, run every internal lane

### Added

- *(protos)* `attributes` service option, `attr` field option and `mcp` method option

## [0.4.8] - 2026-10-04

### Added

- *(protos)* capability_scopes service option for labelled permission groups

## [0.4.7](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.6...api-bones-protos-v0.4.7) - 2026-10-02

### Added

- *(protos)* add revision to OffsetPageResponse

## [0.4.6](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.5...api-bones-protos-v0.4.6) - 2026-10-02

### Added

- *(protos)* add bones.v1.capability_audience service option

## [0.4.5](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.4...api-bones-protos-v0.4.5) - 2026-09-29

### Added

- *(bones)* a provider declares the broker-enforced scopes of a capability it provides

### Fixed

- *(bones)* state broker-scope admission once, group refusals, neutral names
- *(bones)* refuse an event provider whose canonical stream name collides
- *(bones)* broker scopes are service-bound and enforced at registration
- *(bones)* broker scopes are namespaced, subject-free, on an event capability

### Other

- *(proto)* label broker-scope refusal groups A1-A3 and S1-S5

## [0.4.4](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.3...api-bones-protos-v0.4.4) - 2026-09-29

### Added

- *(bones)* a provider labels the capabilities and permissions it defines

## [0.4.3](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.2...api-bones-protos-v0.4.3) - 2026-09-14

### Added

- *(bones)* a service declares the capabilities it serves and requires

## [0.4.2](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.1...api-bones-protos-v0.4.2) - 2026-08-16

### Added

- *(protos)* declare provider capabilities on services

### Fixed

- *(protos)* keep capability examples generic

### Fixed

- Capability annotation examples now use generic service vocabulary only.

## [0.4.1](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.4.0...api-bones-protos-v0.4.1) - 2026-08-15

### Fixed

- *(protos)* reserve recycled AuthzKind numbers, renumber PUBLIC/AUTHENTICATED

## [0.4.0](https://git.brefwiz.com/brefwiz/api-bones/compare/api-bones-protos-v0.3.0...api-bones-protos-v0.4.0) - 2026-08-15

### Added

- *(protos)* [**breaking**] gate RPCs on capability, remove principal-class authz

### Fixed

- *(release)* publish the npm surface to the registry its consumers resolve

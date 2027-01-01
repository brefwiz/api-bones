# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.16.4] - 2027-01-01

### Other

- updated the following local packages: api-bones-protos

## [0.16.3] - 2026-12-30

### Other

- updated the following local packages: api-bones-protos

## [0.16.2] - 2026-12-30

### Other

- updated the following local packages: api-bones-protos

## [0.16.1] - 2026-12-30

### Other

- updated the following local packages: api-bones-protos

## [0.16.0] - 2026-12-30

### Added

- *(automation)* a product marks the read that checks a subject kind

## [0.15.0] - 2026-12-25

### Added

- *(automation)* an automation declares the records it is a procedure for

## [0.14.9] - 2026-12-24

### Other

- updated the following local packages: api-bones-protos

## [0.14.8] - 2026-12-24

### Added

- *(annotations)* let an entity resolver look saved values up

## [0.14.7] - 2026-12-20

### Other

- updated the following local packages: api-bones-protos

## [0.14.6]

### Changed

- in-repo requirement on `api-bones-protos` changed from ^0.16.5 to ^0.16.6

## [0.14.5] - 2026-12-16

### Other

- updated the following local packages: api-bones-protos

## [0.14.4] - 2026-12-16

### Other

- updated the following local packages: api-bones-protos

## [0.14.3] - 2026-12-14

### Other

- updated the following local packages: api-bones-protos

## [0.14.2] - 2026-12-13

### Other

- updated the following local packages: api-bones-protos

## [0.14.1] - 2026-12-13

### Other

- updated the following local packages: api-bones-protos

## [0.14.0] - 2026-12-10

### Other

- updated the following local packages: api-bones-protos

## [0.13.2] - 2026-12-08

### Other

- updated the following local packages: api-bones-protos

## [0.13.1] - 2026-12-08

### Other

- updated the following local packages: api-bones-protos

## [0.13.0] - 2026-12-07

### Other

- updated the following local packages: api-bones-protos

## [0.12.0] - 2026-12-06

### Other

- updated the following local packages: api-bones-protos

## [0.11.0] - 2026-12-04

### Other

- updated the following local packages: api-bones-protos

## [0.10.0] - 2026-12-03

### Other

- updated the following local packages: api-bones-protos

## [0.9.3] - 2026-12-01

### Other

- Merge pull request 'feat(batch): Paged<C> wrapper so any transport can page generated lists' (#346) from feat/paged-wrapper into rc

## [0.9.2] - 2026-12-01

### Other

- updated the following local packages: api-bones-protos

## [0.9.1] - 2026-12-01

### Other

- updated the following local packages: api-bones-protos

## [0.9.0] - 2026-11-28

### Other

- updated the following local packages: api-bones-protos

### Breaking changes merged after the version was prepared

- feat(sdk)!: polyglot SDK foundation with TypeScript, Kotlin and Swift wrappers (epic #242 stage 1)
- feat(batch)!: fixed 768 KiB request limit and explicit batches of message items

## [0.8.0] - 2026-11-27

### Added

- *(sdk)* [**breaking**] the Rust core owns Retry-After and per-call prefetch; the test service scripts failing, counted expiry and widget parts

## [0.7.9] - 2026-11-21

### Other

- updated the following local packages: api-bones-protos

## [0.7.8] - 2026-11-21

### Other

- updated the following local packages: api-bones-protos

## [0.7.7] - 2026-11-20

### Other

- updated the following local packages: api-bones-protos

## [0.7.6] - 2026-11-20

### Other

- updated the following local packages: api-bones-protos

## [0.7.5] - 2026-11-20

### Other

- updated the following local packages: api-bones-protos

## [0.7.4] - 2026-11-16

### Other

- updated the following local packages: api-bones-protos

## [0.7.3] - 2026-11-16

### Other

- updated the following local packages: api-bones-protos

## [0.7.2] - 2026-11-15

### Other

- updated the following local packages: api-bones-protos

## [0.7.1] - 2026-11-15

### Added

- *(protos)* a keyed write is scoped to its principal, embeds no second key, and a body-less one has no conflict

## [0.7.0] - 2026-11-15

### Added

- *(protos)* a keyed write declares its idempotency key, single and batch alike

## [0.6.1] - 2026-11-13

### Added

- *(batch,nested-write)* an existing record is an item's own refusal; a nested write may name a sibling service's method

## [0.6.0] - 2026-11-13

### Added

- *(automation)* nested_write_of children are the named write's child, never on a read

## [0.5.0] - 2026-11-12

### Added

- *(batch_of)* a batch keeps its single's idempotency level; write batches and the aborted item outcome

## [0.4.1] - 2026-11-12

### Other

- updated the following local packages: api-bones-protos

## [0.4.0] - 2026-11-11

### Added

- [**breaking**] api-bones-transport, the one fleet Connect client transport

### Breaking changes merged after the version was prepared

- feat!: api-bones-transport, the one fleet Connect client transport
- feat!: api-bones-transport, the one fleet Connect client transport

## [0.3.2] - 2026-11-11

### Other

- updated the following local packages: api-bones-protos

## [0.3.1] - 2026-11-08

### Fixed

- *(automation)* read actions and triggers without the manifest proto

## [0.3.0] - 2026-11-08

### Added

- *(automation)* nested_write_of names a unary write

## [0.2.15] - 2026-11-08

### Added

- *(protos)* add bones.v1.nested_write_of for atomic nested child writes

## [0.2.14] - 2026-11-06

### Added

- *(sdk)* paged client fails closed, platform composition, Rust paging emitter

### Added

- Emit Rust page traits and platform-client list extension methods from descriptor paging policy.

## [0.2.13] - 2026-11-05

### Other

- updated the following local packages: api-bones-protos

## [0.2.12] - 2026-11-05

### Other

- updated the following local packages: api-bones-protos

## [0.2.11] - 2026-11-05

### Added

- platform pagination, safe batch providers and typed fields

## [0.2.10] - 2026-11-05

### Added

- *(automation)* check a product's declarations without its identity

### Added

- `check_surface`: a product's build applies the compiler's rules to its
  declarations without its identity and gets the `declaration_digest` its
  release manifest carries.

### Changed

- `compile` refuses a template that names the declaring product (M1); its own
  triggers and actions are referenced with `product` empty.

## [0.2.9] - 2026-11-04

### Added

- *(automation)* validate documents against admitted manifests

### Added

- Shared document admission and publish check against admitted product manifests,
  including cross-product binding types and required parameter values at publish.

## [0.2.8] - 2026-11-02

### Other

- updated the following local packages: api-bones-protos

## [0.2.7] - 2026-11-01

### Other

- updated the following local packages: api-bones-protos

## [0.2.6] - 2026-10-31

### Other

- updated the following local packages: api-bones-protos

## [0.2.5] - 2026-10-28

### Other

- *(license)* clear license-boundary errors

## [0.2.4] - 2026-10-26

### Other

- updated the following local packages: api-bones-protos

## [0.2.3] - 2026-10-24

### Added

- *(automation)* refuse a batch_of that names no sibling or widens its authorization

## [0.2.2] - 2026-10-23

### Other

- updated the following local packages: api-bones-protos

## [0.2.1] - 2026-10-18

### Other

- updated the following local packages: api-bones-protos

## [0.2.0] - 2026-10-18

### Added

- *(automation)* compiler refuses A4, A5, A6 and C1

### Other

- *(release)* metadata for #166

## [0.1.0] - 2026-10-17

### Added

- *(automation)* [**breaking**] manifest compiler, DSSE signature and policy schema refusal

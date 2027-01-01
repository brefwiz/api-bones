# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.38.13] - 2027-01-01

### Other

- updated the following local packages: api-bones-protos, api-bones-i18n, api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.12] - 2027-01-01

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.11] - 2026-12-31

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.10] - 2026-12-31

### Other

- updated the following local packages: api-bones, api-bones, api-bones-batch, api-bones-transport, api-bones-transport, api-bones-page

## [0.38.9] - 2026-12-30

### Added

- *(sdk)* opt-in source refusal and sensitive relayed credential header

## [0.38.8] - 2026-12-30

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.7] - 2026-12-30

### Added

- *(protos)* add purchaser and organization-people audiences and PlanRequirement

## [0.38.6] - 2026-12-30

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.5] - 2026-12-29

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.4] - 2026-12-29

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.3] - 2026-12-29

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.38.2] - 2026-12-29

### Added

- *(transport)* make the server trust SPIFFE ID optional under Node

## [0.38.1] - 2026-12-28

### Added

- *(transport)* expose the caller's own SPIFFE ID, add a server-only transport

## [0.38.0] - 2026-12-28

### Fixed

- *(transport)* [**breaking**] an operator's server ID alone admits its peer

### Changed

- **Breaking:** a session's `serverTrust` admits only a server whose leaf carries exactly `serverSpiffeId`, signed directly by a root of `trustPem`. A certificate that names the URL host without that ID is refused.

## [0.37.4] - 2026-12-28

### Fixed

- *(sdk-lane)* release lane ids on last drop

## [0.37.3] - 2026-12-28

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.37.2] - 2026-12-28

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.37.1] - 2026-12-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.37.0] - 2026-12-27

### Added

- *(connect)* [**breaking**] retire stale reads and add the TypeScript operator peer

### Fixed

- A read made after a change no longer joins one already on the wire. `call::retire_reads()` retires the reads on the wire of the whole process; a write made through `Call::unary` or `Call::batch` does the same by itself when it ends, however it ends. Callers already waiting keep their answer.

## [0.36.4] - 2026-12-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.36.3] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.36.2] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.36.1] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.36.0] - 2026-12-26

### Added

- [**breaking**] judge lane passes on their union and relay a credential on pinned sends

## [0.35.1] - 2026-12-25

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.35.0] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.34.1] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.34.0] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.33.0] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.32.2] - 2026-12-24

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.32.1] - 2026-12-24

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-transport, api-bones-page, api-bones-batch

## [0.32.0] - 2026-12-24

### Added

- *(sdk)* [**breaking**] a Node session calls a fleet server under a stated server trust

## [0.31.3] - 2026-12-23

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.31.2] - 2026-12-22

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.31.1] - 2026-12-22

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.31.0] - 2026-12-22

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.7] - 2026-12-21

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.6] - 2026-12-20

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.5] - 2026-12-18

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.4] - 2026-12-17

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.3]

### Changed

- in-repo requirement on `api-bones` changed from ^49.2.0 to ^49.2.1
- in-repo requirement on `api-bones` changed from ^49.2.0 to ^49.2.1
- in-repo requirement on `api-bones-i18n` changed from ^0.11.5 to ^0.11.6
- in-repo requirement on `api-bones-page` changed from ^0.35.2 to ^0.35.3
- in-repo requirement on `api-bones-protos` changed from ^0.16.5 to ^0.16.6

## [0.30.2] - 2026-12-16

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.1] - 2026-12-16

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.30.0] - 2026-12-16

### Fixed

- *(sdk-call-gen)* [**breaking**] check a raised error against every package of a typescript lane

## [0.29.0] - 2026-12-16

### Added

- *(sdk)* [**breaking**] share concurrent identical reads in the Rust call layer

### Added

- `Call::unary_shared`: concurrent identical reads of a method the generated descriptor declares unary `NO_SIDE_EFFECTS` send one request. Each caller gets its own copy of the answer or the error and runs its own identity check; a caller that gives up leaves alone and the request is cancelled when the last caller leaves. Calls with an unknown or empty identity, writes, and `Call::unary` stay unshared. A shared read runs under the deadline of the caller that launched it, so a later joiner can be cut short by up to its join delay. No option enables or tunes it.

## [0.28.1] - 2026-12-15

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.27.6] - 2026-12-14

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.27.5] - 2026-12-14

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.27.4] - 2026-12-14

### Fixed

- *(sdk)* one retry owner for a list page

## [0.27.3] - 2026-12-13

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.27.2] - 2026-12-13

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-i18n, api-bones-transport, api-bones-page, api-bones-batch

## [0.27.1] - 2026-12-13

### Added

- *(sdk-client)* client SDK identity header, formatter and parser

## [0.27.0] - 2026-12-11

### Added

- *(sdk-gen)* [**breaking**] a client opened over a shared client

## [0.26.0] - 2026-12-11

### Other

- updated the following local packages: api-bones-i18n, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.25.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.24.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.23.4] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.23.3] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-transport, api-bones-batch

## [0.23.2] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.23.1] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.23.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] resume a ListCall at a former cursor

## [0.22.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] generate host query, peer openers, bins, static and root exports, and error code readers

## [0.21.2] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.21.1] - 2026-12-09

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.21.0] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

### Breaking changes merged after the version was prepared

- feat(sdk)!: send the session's locale on every call (#374 W1b)

## [0.20.3] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.20.2] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.20.1] - 2026-12-08

### Other

- updated the following local packages: api-bones-protos, api-bones-i18n, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.20.0] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.19.0] - 2026-12-07

### Added

- *(sdk)* [**breaking**] answer proto from hosts, pin dialed servers, read errors typed

## [0.18.1] - 2026-12-07

### Fixed

- *(sdk)* renew and end a session only for a refusal the credential source claims

## [0.18.0] - 2026-12-07

### Fixed

- *(sdk)* [**breaking**] let an in-fleet call through a transport that holds a client certificate

## [0.17.0] - 2026-12-07

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.16.1] - 2026-12-07

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.16.0] - 2026-12-07

### Added

- *(sdk-macros)* [**breaking**] export streams from #[client(object)] impls

## [0.15.1] - 2026-12-06

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.15.0] - 2026-12-06

### Added

- *(sdk)* [**breaking**] redaction, peer policy, pinned peers, baggage and Node call routing in the Rust core

## [0.14.1] - 2026-12-06

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.14.0] - 2026-12-05

### Added

- *(sdk)* [**breaking**] server peer sets, peer policy and retained bytes hosts

## [0.13.0] - 2026-12-04

### Added

- *(sdk)* [**breaking**] client identity, host interfaces, oneof wrappers and the page-bridge lane

## [0.12.1] - 2026-12-04

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.12.0] - 2026-12-04

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.11.1] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones, api-bones-batch, api-bones-transport, api-bones-page

## [0.11.0] - 2026-12-03

### Other

- updated the following local packages: api-bones-i18n, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.10.1] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.10.0] - 2026-12-03

### Added

- *(sdk-testkit)* [**breaking**] TypeScript lane over a unix socket; publish testkit and call-gen privately

## [0.9.9] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-batch, api-bones-transport

## [0.9.8] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.9.7] - 2026-12-02

### Other

- updated the following local packages: api-bones-batch

## [0.9.6] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.9.5] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.9.4] - 2026-12-02

### Added

- *(batch)* renew a refused credential once

## [0.9.3] - 2026-12-01

### Other

- updated the following local packages: api-bones, api-bones, api-bones-batch, api-bones-transport, api-bones-page

## [0.9.2] - 2026-12-01

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.9.1] - 2026-12-01

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.9.0] - 2026-12-01

### Added

- *(sdk-testkit)* [**breaking**] generate every language's sdk-call e2e from the Rust cucumber steps

## [0.8.0] - 2026-11-30

### Added

- *(sdk)* [**breaking**] one Rust list walk behind generated TypeScript, Kotlin and Swift wrappers

## [0.7.2] - 2026-11-29

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.7.1] - 2026-11-29

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.7.0] - 2026-11-28

### Other

- updated the following local packages: api-bones-protos, api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

### Breaking changes merged after the version was prepared

- feat(sdk)!: polyglot SDK foundation with TypeScript, Kotlin and Swift wrappers (epic #242 stage 1)
- feat(sdk)!: anchored-peer profile with connect-time destination refusal
- feat(sdk)!: Node host exchange for workload identity
- fix(sdk-call)!: a batch's budget starts at its first read

## [0.6.0] - 2026-11-27

### Fixed

- *(tls)* [**breaking**] library crates select webpki roots; native roots are the binary's choice

## [0.5.0] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.4.1] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.4.0] - 2026-11-27

### Added

- *(sdk)* [**breaking**] the Rust core owns Retry-After and per-call prefetch; the test service scripts failing, counted expiry and widget parts

## [0.3.5] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.3.4] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-transport, api-bones-page, api-bones-batch

## [0.3.3] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-batch

## [0.3.2] - 2026-11-27

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-batch

## [0.3.1] - 2026-11-26

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-batch

## [0.3.0] - 2026-11-26

### Added

- *(sdk-gen)* [**breaking**] resolve wrapper package metadata from cargo metadata and expose from_host options

## [0.2.0] - 2026-11-26

### Other

- updated the following local packages: api-bones, api-bones, api-bones-page, api-bones-batch

### Breaking changes merged after the version was prepared

- feat(sdk)!: typed list/watch/batch calls with per-identity revision cache, and the TypeScript wrapper package
- feat(sdk)!: typed list/watch/batch calls with per-identity revision cache, and the TypeScript wrapper package

## [0.1.0] - 2026-11-25

### Added

- *(sdk)* [**breaking**] L2 call helper, sdk-call surface and wasm-size probe

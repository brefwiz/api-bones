# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.38.13] - 2027-01-01

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.12] - 2027-01-01

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.11] - 2026-12-31

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.10] - 2026-12-31

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.9] - 2026-12-30

### Added

- *(sdk)* opt-in source refusal and sensitive relayed credential header

## [0.38.8] - 2026-12-30

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.7] - 2026-12-30

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.6] - 2026-12-30

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.5] - 2026-12-29

### Other

- updated the following local packages: api-bones, api-bones

## [0.38.4] - 2026-12-29

### Fixed

- *(transport)* admit a named operator peer through an intermediate that may vouch for it

## [0.38.3] - 2026-12-29

### Fixed

- *(transport)* replay once when TCP connect is refused or times out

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

- **Breaking:** `HttpTransport::operator(anchor, Some(id))` and `ServerTrust` admit only a leaf that carries exactly `id`, signed directly by a root of the anchor. A certificate that names the URL host without that ID is `PEER_IDENTITY_REFUSED`. Pass `None` to `operator` to admit a peer by its host name.

## [0.37.4] - 2026-12-28

### Other

- updated the following local packages: api-bones, api-bones

## [0.37.3] - 2026-12-28

### Other

- updated the following local packages: api-bones, api-bones

## [0.37.2] - 2026-12-28

### Other

- updated the following local packages: api-bones, api-bones

## [0.37.1] - 2026-12-27

### Other

- updated the following local packages: api-bones, api-bones

## [0.37.0] - 2026-12-27

### Added

- *(connect)* [**breaking**] retire stale reads and add the TypeScript operator peer

### Changed

- **Breaking:** `HttpTransport::operator(anchor, server_id)` takes `server_id` as `Option<&str>`. Pass `Some(id)` for the previous behaviour; `None` admits a peer by the URL host name and its path alone, for a caller with no trust domain to name.
- **Breaking:** an operator URL names its host by name (no numeric or `0x` last label) with no port or one in 1 to 65535; a port that is no port number is refused on every transport instead of dialed on the default one.
- **Breaking:** under Node a chain not proven to the anchor is `PEER_ANCHOR_REFUSED`, not `PEER_IDENTITY_REFUSED`.
- A certificate that carries `keyUsage` needs `keyCertSign` as an intermediate and `digitalSignature` as a leaf.
- An operator transport refuses every call once all anchor roots have expired.

### Fixed

- An `HttpTransport::operator` whose `server_id` is not an exact SPIFFE ID refuses every call before any connection, as TypeScript's `operatorPeer` refuses it; such an ID no longer reaches a peer certified for the URL host.

## [0.36.4] - 2026-12-27

### Other

- updated the following local packages: api-bones, api-bones

## [0.36.3] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones

## [0.36.2] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones

## [0.36.1] - 2026-12-26

### Other

- updated the following local packages: api-bones, api-bones

## [0.36.0] - 2026-12-26

### Added

- [**breaking**] judge lane passes on their union and relay a credential on pinned sends

## [0.35.1] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones

## [0.35.0] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones

## [0.34.1] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones

## [0.34.0] - 2026-12-25

### Other

- updated the following local packages: api-bones, api-bones

## [0.33.0] - 2026-12-25

### Fixed

- *(transport)* [**breaking**] bound a workload trust bundle apart from a caller's anchor

## [0.32.2] - 2026-12-24

### Other

- updated the following local packages: api-bones, api-bones

## [0.32.1] - 2026-12-24

### Other

- updated the following local packages: api-bones, api-bones

## [0.32.0] - 2026-12-24

### Added

- *(sdk)* [**breaking**] a Node session calls a fleet server under a stated server trust

## [0.31.3] - 2026-12-23

### Fixed

- *(transport)* state the Workload API's gRPC refusal

## [0.31.2] - 2026-12-22

### Added

- *(transport)* operator-credential constructor; ship wasm glue declarations

## [0.31.1] - 2026-12-22

### Other

- updated the following local packages: api-bones, api-bones

## [0.31.0] - 2026-12-22

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.7] - 2026-12-21

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.6] - 2026-12-20

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.5] - 2026-12-18

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.4] - 2026-12-17

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.3]

### Changed

- in-repo requirement on `api-bones` changed from ^49.2.0 to ^49.2.1
- in-repo requirement on `api-bones` changed from ^49.2.0 to ^49.2.1

## [0.30.2] - 2026-12-16

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.1] - 2026-12-16

### Other

- updated the following local packages: api-bones, api-bones

## [0.30.0] - 2026-12-16

### Other

- updated the following local packages: api-bones, api-bones

## [0.29.0] - 2026-12-16

### Added

- *(sdk)* [**breaking**] share concurrent identical reads in the Rust call layer

### Added

- `session_csrf`: a read-only accessor of the page-shared CSRF synchronizer for an origin, so the call layer can tell browser sessions apart.

## [0.28.1] - 2026-12-15

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.6] - 2026-12-14

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.5] - 2026-12-14

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.4] - 2026-12-14

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.3] - 2026-12-13

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.2] - 2026-12-13

### Other

- updated the following local packages: api-bones, api-bones

## [0.27.1] - 2026-12-13

### Added

- *(sdk-client)* client SDK identity header, formatter and parser

## [0.27.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones

## [0.26.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones

## [0.25.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones

## [0.24.0] - 2026-12-11

### Other

- updated the following local packages: api-bones, api-bones

## [0.23.4] - 2026-12-10

### Added

- *(sdk-gen)* descriptor-free enum name unions for the TypeScript wrapper

## [0.23.3] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones

## [0.23.2] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones

## [0.23.1] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones

## [0.23.0] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones

## [0.22.0] - 2026-12-10

### Added

- *(sdk)* [**breaking**] generate host query, peer openers, bins, static and root exports, and error code readers

## [0.21.2] - 2026-12-10

### Other

- updated the following local packages: api-bones, api-bones

## [0.21.1] - 2026-12-09

### Added

- *(transport)* open a peer's connection ahead of its first request

## [0.21.0] - 2026-12-09

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.6] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.5] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.4] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.3] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.2] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.1] - 2026-12-08

### Other

- updated the following local packages: api-bones, api-bones

## [0.20.0] - 2026-12-08

### Added

- *(sdk-gen)* [**breaking**] keep test_only exports out of published packages

## [0.19.0] - 2026-12-07

### Added

- *(sdk)* [**breaking**] answer proto from hosts, pin dialed servers, read errors typed

## [0.18.1] - 2026-12-07

### Other

- updated the following local packages: api-bones, api-bones

## [0.18.0] - 2026-12-07

### Fixed

- *(sdk)* [**breaking**] let an in-fleet call through a transport that holds a client certificate

## [0.17.0] - 2026-12-07

### Fixed

- *(transport)* [**breaking**] ask the platform Workload API socket with spiffe-client 0.56

## [0.16.1] - 2026-12-07

### Added

- *(transport)* native ambient Workload API transport with a peer policy

## [0.16.0] - 2026-12-07

### Other

- updated the following local packages: api-bones, api-bones

## [0.15.1] - 2026-12-06

### Other

- updated the following local packages: api-bones, api-bones

## [0.15.0] - 2026-12-06

### Added

- *(sdk)* [**breaking**] redaction, peer policy, pinned peers, baggage and Node call routing in the Rust core

## [0.14.1] - 2026-12-06

### Other

- updated the following local packages: api-bones, api-bones

## [0.14.0] - 2026-12-05

### Added

- *(sdk)* [**breaking**] server peer sets, peer policy and retained bytes hosts

## [0.13.0] - 2026-12-04

### Added

- *(sdk)* [**breaking**] client identity, host interfaces, oneof wrappers and the page-bridge lane

## [0.12.1] - 2026-12-04

### Fixed

- *(connect-ts)* a leaf ./retry entry and a lazy catalog loader table

## [0.12.0] - 2026-12-04

### Other

- updated the following local packages: api-bones, api-bones

## [0.11.1] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones

## [0.11.0] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones

## [0.10.1] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones

## [0.10.0] - 2026-12-03

### Added

- *(sdk-testkit)* [**breaking**] TypeScript lane over a unix socket; publish testkit and call-gen privately

## [0.9.8] - 2026-12-03

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.7] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.6] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.5] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.4] - 2026-12-02

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.3] - 2026-12-01

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.2] - 2026-12-01

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.1] - 2026-12-01

### Other

- updated the following local packages: api-bones, api-bones

## [0.9.0] - 2026-12-01

### Added

- *(sdk-testkit)* [**breaking**] generate every language's sdk-call e2e from the Rust cucumber steps

## [0.8.0] - 2026-11-30

### Other

- updated the following local packages: api-bones, api-bones

## [0.7.2] - 2026-11-29

### Other

- updated the following local packages: api-bones, api-bones

## [0.7.1] - 2026-11-29

### Other

- updated the following local packages: api-bones, api-bones

## [0.7.0] - 2026-11-28

### Added

- *(protos)* ServiceOptions declares invitation reference namespaces

### Breaking changes merged after the version was prepared

- feat(sdk)!: polyglot SDK foundation with TypeScript, Kotlin and Swift wrappers (epic #242 stage 1)
- feat(sdk)!: anchored-peer profile with connect-time destination refusal
- feat(sdk)!: Node host exchange for workload identity

## [0.6.0] - 2026-11-27

### Other

- updated the following local packages: api-bones

## [0.5.0] - 2026-11-27

### Other

- updated the following local packages: api-bones

## [0.4.1] - 2026-11-27

### Other

- updated the following local packages: api-bones

## [0.4.0] - 2026-11-27

### Added

- *(sdk)* [**breaking**] the Rust core owns Retry-After and per-call prefetch; the test service scripts failing, counted expiry and widget parts

## [0.3.2] - 2026-11-27

### Other

- updated the following local packages: api-bones

## [0.3.1] - 2026-11-27

### Added

- *(reach)* call-failure reach class and replay rule

## [0.3.0] - 2026-11-26

### Added

- *(sdk-gen)* [**breaking**] resolve wrapper package metadata from cargo metadata and expose from_host options

## [0.2.0] - 2026-11-25

### Added

- *(sdk-runtime)* add the @brefwiz/api-bones-sdk-runtime package

### Breaking changes merged after the version was prepared

- feat(sdk): L2 call helper, sdk-call surface and wasm-size probe

## [0.1.1] - 2026-11-11

### Other

- *(release)* metadata for #214

## [0.1.0] - 2026-11-11

### Added

- [**breaking**] api-bones-transport, the one fleet Connect client transport

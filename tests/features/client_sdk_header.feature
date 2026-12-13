# SPDX-License-Identifier: MIT
@library @rust-sdk-only
Feature: An SDK client reports its identity in one request header

  An SDK sends `x-client-sdk: <language>/<semver>;core=<semver>;runtime=<runtime>`.
  A server reads it and never fails a request over it: no header reads as
  `unknown`, and a value it does not list reads as `other`. Versions are counted
  by `major.minor`, and a server keeps a bounded number of them per language.
  The value is self-reported and is never an authorization, rate-limit or
  routing input. The parser and formatter are Rust alone: a TypeScript SDK
  formats the value in its wasm core.

  @state:happy
  Scenario Outline: A server reads back what an SDK core formatted
    Given a request from an SDK in "<language>" at version "<version>" on core "1.0.0" running in "<runtime>"
    When a server reads the request
    Then the request is counted as "<language>" version "<bucket>" runtime "<runtime>"

    Examples:
      | language   | version               | bucket | runtime |
      | rust       | 0.54.2                | 0.54   | native  |
      | typescript | 10.20.30-rc.1+build.5 | 10.20  | browser |
      | typescript | 1.2.3                 | 1.2    | node    |

  @state:happy
  Scenario: A request with no identity header is counted as unknown
    Given a request with no identity header
    When a server reads the request
    Then the request is counted as "unknown" version "unknown" runtime "unknown"

  @state:error
  Scenario Outline: A value a server does not list is counted as other
    Given a request whose identity header is "<value>"
    When a server reads the request
    Then the request is counted as "other" version "other" runtime "other"

    Examples:
      | value                               |
      | rust/999.0.0;runtime=admin          |
      | rust/1.2.3;core=1.2.3;runtime=admin |
      | go/1.2.3;core=1.2.3;runtime=native  |
      | rust/latest;core=1.2.3;runtime=node |

  @state:error
  Scenario: An oversized value is counted as other
    Given a request whose identity header is longer than a server reads
    When a server reads the request
    Then the request is counted as "other" version "other" runtime "other"

  @state:error
  Scenario: A new version past the cap is counted as other
    Given a server that has seen as many "rust" versions as it keeps
    And a request whose identity header is "rust/2.0.0;core=1.0.0;runtime=native"
    When a server reads the request
    Then the request is counted as "other" version "other" runtime "other"

  @state:happy
  Scenario: A version already kept is still counted once the cap is full
    Given a server that has seen as many "rust" versions as it keeps
    And a request whose identity header is "rust/1.0.0;core=1.0.0;runtime=native"
    When a server reads the request
    Then the request is counted as "rust" version "1.0" runtime "native"

  @state:error
  Scenario: An SDK cannot format a version that is no semver
    Given an SDK in "rust" at version "latest" on core "1.0.0" running in "native"
    When the SDK formats its header
    Then the SDK is refused a header

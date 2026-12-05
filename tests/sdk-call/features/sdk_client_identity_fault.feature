# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A client identity fault of a TypeScript host opens no session

  A client identity states its members and no other: a misspelled pin is
  refused, never dropped with the server left unpinned. Rust has no target
  here: its type system forbids stating an unknown member.

  Background:
    Given the authorities "servers", "callers" and "strangers"
    And the server "vault" of "servers" requires a client certificate of "callers"
    And the server "ledger" of "servers" identified as "spiffe://example.test/svc/ledger" requires a client certificate of "callers"

  @state:error
  Scenario: A client identity stating peerSpiffeId is refused
    Given the caller "ada" holds a certificate of "callers", trusts "servers" and states "spiffe://example.test/svc/other" as "peerSpiffeId"
    When "ada" asks "ledger" who they are through the SDK
    Then "ada" is refused as invalid_argument
    And the server "ledger" saw 0 requests

# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A function of a client module answers through the SDK

  A module of functions needs no client and no server: Rust calls the module,
  a wrapper calls the export of its package.

  @state:happy
  Scenario: A function of a client module answers through the SDK
    When the caller doubles 21 through the SDK module
    Then the static answer is 42
    And the wrapper lists "doubled" as a "sync" method of the surface "sdk-client-module"

  @state:error
  Scenario: A function of a client module refuses a value it cannot answer
    When the caller doubles 3000000000 through the SDK module
    Then the call is refused with the platform code "VALIDATION_FAILED"

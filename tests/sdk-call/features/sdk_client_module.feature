# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A function of a client module answers through the SDK

  A client module groups the functions of a package: Rust calls the module, a
  wrapper calls the export of its package. A service client is such an export
  too, and opens without the other clients of its service.

  @state:happy
  Scenario: A function of a client module answers through the SDK
    When the caller doubles 21 through the SDK module
    Then the static answer is 42
    And the wrapper lists "doubled" as a "sync" method of the surface "sdk-client-module"

  @state:error
  Scenario: A function of a client module refuses a value it cannot answer
    When the caller doubles 3000000000 through the SDK module
    Then the call is refused with the platform code "VALIDATION_FAILED"

  @state:happy
  Scenario: A client opened alone answers its call
    Given the caller is anonymous
    And the widgets server has the widget "w1" named "Anvil"
    And the caller has opened the widgets client alone
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"

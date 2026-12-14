# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A refusal of the opener package reaches the caller typed

  A package with no client of its own refuses a call with the same typed error
  every other package of the SDK raises.

  @state:error
  Scenario: A refused opening keeps its code, emitter, codes and argument
    Given the opener package is ready
    When the caller asks the opener package to refuse an opening
    Then the opening is refused as "OPENING_REFUSED" by the emitter "api-bones-test-service-opener"
    And the refused opening reads the Connect code "permission_denied" and the platform code "FORBIDDEN"
    And the refused opening reads the message "the opener refuses every opening"
    And the refused opening reads the argument "attempts" as 3

# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A plan refusal is not retryable and says what the plan is short of

  A caller reads from the error itself which item of which product the plan is
  short of. The SDK does not send the call again, even when the refusal names a
  wait.

  Background:
    Given the caller is anonymous

  @state:error
  Scenario: A reached limit is read from the refusal and sent once
    Given the widgets server refuses the widget "w1" as over the limit of "seats" of the product "scheduling" with 5 used of 5 and a Retry-After of 1 seconds
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "PLAN_LIMIT_REACHED"
    And the refusal may not be retried
    And the refusal names the reached limit of "seats" of the product "scheduling" with 5 used of 5
    And the server saw 1 request(s)

  @state:error
  Scenario: A requirement of an unknown kind is not read and the refusal is sent once
    Given the widgets server refuses the widget "w1" with a plan requirement of an unknown kind and a Retry-After of 1 seconds
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "PLAN_LIMIT_REACHED"
    And the refusal may not be retried
    And the refusal names no plan requirement and no wait
    And the server saw 1 request(s)

  @state:error
  Scenario: Every error info of a refusal is read in order
    Given the widgets server refuses the widget "w1" as over a limit, also naming "SHORT" of "api-bones-test-service" with 3 missing units
    When the caller gets the widget "w1" from the widgets client
    Then the call is refused with the code "PLAN_LIMIT_REACHED"
    And the refusal carries 2 error infos
    And error info 1 of the refusal is "PLAN_LIMIT_REACHED" of no emitter with no argument
    And error info 2 of the refusal is "SHORT" of "api-bones-test-service" with 3 as "missing_units"
    And the server saw 1 request(s)

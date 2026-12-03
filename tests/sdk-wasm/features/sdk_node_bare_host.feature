# SPDX-License-Identifier: MIT
@library @sdk-call @node-transport @ts-sdk-only
Feature: A Node host without the api-bones exchange refuses the call and does not fall back

  The installed exchange is permanent for the life of the process, so a host
  without one is a process that starts without one. A call from such a host
  is refused: it never falls back to the public net.

  @state:error
  @bare-host
  Scenario: A Node host without the api-bones exchange refuses the call and does not fall back
    Given the caller is anonymous
    And a public HTTP/1.1 peer that answers every request with 404
    And the host has no api-bones exchange
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the platform code "PRECONDITION_FAILED"
    And the call is refused with the Connect code "failed_precondition"
    And the call is refused by the emitter ""
    And the refusal says "exchange"
    And the peer served 0 requests

# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export asks an interface the caller implements

  An export borrows an interface of the caller's own program, asks it while the
  call runs and answers with what it said. Nothing is sent to a server.

  @state:happy
  Scenario: A claim the caller's claims take is claimed
    Given the caller keeps widget claims that answer true
    When the caller claims the widget "w1" through the SDK
    Then the widget is claimed
    And the claims were asked once, about the widget "w1" at 1900000000123

  @state:error
  Scenario: A claim the caller's claims refuse is not claimed
    Given the caller keeps widget claims that answer false
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed
    And the claims were asked once, about the widget "w1" at 1900000000123

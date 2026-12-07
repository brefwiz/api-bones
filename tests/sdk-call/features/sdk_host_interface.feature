# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An export asks an interface the caller implements

  An export borrows an interface of the caller's own program, asks it while the
  call runs and answers with what it said. Nothing is sent to a server. An
  export may also retain an interface that answers bytes or a message, and the
  object it answers asks it again on each read.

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

  @state:happy
  Scenario: A claim the caller's claims release is unclaimed
    Given the caller keeps widget claims that answer true to an unclaim
    When the caller unclaims the widget "w1" through the SDK
    Then the claim is released
    And the claims were asked once to unclaim, about the widget "w1"

  @state:error
  Scenario: A claim the caller's claims keep is not released
    Given the caller keeps widget claims that answer false to an unclaim
    When the caller unclaims the widget "w1" through the SDK
    Then the claim is not released
    And the claims were asked once to unclaim, about the widget "w1"

  @state:error
  Scenario: Claims that cannot answer an unclaim refuse it
    Given the caller keeps widget claims that cannot answer an unclaim, failing with a secret
    When the caller unclaims the widget "w1" through the SDK
    Then the unclaim is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the claims were asked once to unclaim, about the widget "w1"
    And the secret appears in no rendering of the refusal, no span and no process output

  @state:happy
  Scenario: Labels that answer at once are read
    Given the caller watches widget labels that answer "first" at once
    When the caller reads the label of the widget "w1" through the SDK
    Then the label read is "first"
    And the labels were asked about the widget "w1" 1 time(s)

  @state:happy
  Scenario: Labels that answer later are read
    Given the caller watches widget labels that answer "first" after a delay
    When the caller reads the label of the widget "w1" through the SDK
    Then the label read is "first"
    And the labels were asked about the widget "w1" 1 time(s)

  @state:happy
  Scenario: Retained labels are asked again on the next read
    Given the caller watches widget labels that answer "first" at once
    When the caller reads the label of the widget "w1" through the SDK
    Then the label read is "first"
    When the labels now keep "second"
    And the caller reads the label of the widget "w1" through the SDK
    Then the label read is "second"
    And the labels were asked about the widget "w1" 2 time(s)

  @state:error
  Scenario: Labels that cannot answer refuse the read
    Given the caller watches widget labels that cannot answer
    When the caller reads the label of the widget "w1" through the SDK
    Then the read is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the labels were asked about the widget "w1" 1 time(s)

  @state:error
  Scenario: A read still pending past its bound is refused
    Given the caller watches widget labels that stay pending
    When the caller reads the label of the widget "w1" within 20 milliseconds through the SDK
    Then the read is refused DEADLINE_EXCEEDED
    And the labels were asked about the widget "w1" 1 time(s)

  @state:happy
  Scenario: A card the labels answer at once is read
    Given the caller watches widget labels that answer "Anvil" at once
    When the caller reads the card of the widget "w1" through the SDK
    Then the card read is of the widget "w1", named "Anvil"
    And the labels were asked about the widget "w1" 1 time(s)

  @state:happy
  Scenario: A card the labels answer later is read
    Given the caller watches widget labels that answer "Anvil" after a delay
    When the caller reads the card of the widget "w1" through the SDK
    Then the card read is of the widget "w1", named "Anvil"
    And the labels were asked about the widget "w1" 1 time(s)

  @state:error
  Scenario: Labels that cannot answer refuse the card read
    Given the caller watches widget labels that cannot answer
    When the caller reads the card of the widget "w1" through the SDK
    Then the read is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the labels were asked about the widget "w1" 1 time(s)

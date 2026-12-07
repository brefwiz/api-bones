# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An interface that cannot answer claims nothing

  An interface of the caller's own program answers a boolean at once. Anything
  else fails closed: a method that returns a boolean alone reads as no, so the
  export answers that nothing was claimed and throws nothing, and a method that
  may refuse makes the export refuse. A rejection the caller returns is never
  left unhandled. Rust has no target here: its type system forbids each of
  these answers.

  @state:error
  Scenario: Claims that throw claim nothing
    Given the caller keeps widget claims that throw
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed
    And the claims were asked once, about the widget "w1" at 1900000000123

  @state:error
  Scenario Outline: Claims that answer anything but a boolean claim nothing
    Given the caller keeps widget claims that answer with <answer>
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed
    And the claims were asked once, about the widget "w1" at 1900000000123

    Examples:
      | answer            |
      | the string true   |
      | the number 1      |
      | a promise of true |

  @state:error
  Scenario: Claims without the claim member claim nothing
    Given the caller keeps widget claims that lack the claim member
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed

  @state:error
  Scenario: A null in place of the claims claims nothing
    Given the caller passes null in place of the widget claims
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed

  @state:error
  Scenario: Claims whose claim returns a rejecting promise claim nothing and leave no rejection unhandled
    Given the caller keeps widget claims whose claim returns a rejecting promise
    When the caller claims the widget "w1" through the SDK
    Then the widget is not claimed
    And the claims were asked once, about the widget "w1" at 1900000000123
    And no rejection was left unhandled

  @state:error
  Scenario Outline: Claims that cannot answer an unclaim refuse it
    Given the caller keeps widget claims whose unclaim <fault>
    When the caller unclaims the widget "w1" through the SDK
    Then the unclaim is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the claims were asked once to unclaim, about the widget "w1"
    And the secret appears in no rendering of the refusal, no span and no process output
    And no rejection was left unhandled

    Examples:
      | fault                                       |
      | throws the secret                           |
      | returns a promise rejecting with the secret |
      | answers a promise of true                   |
      | answers the string true                     |
      | answers the number 1                        |

  @state:error
  Scenario Outline: Claims with no unclaim to ask refuse it
    Given the caller <claims>
    When the caller unclaims the widget "w1" through the SDK
    Then the unclaim is refused SERVICE_UNAVAILABLE with "the host could not answer"

    Examples:
      | claims                                           |
      | keeps widget claims that lack the unclaim member |
      | passes null in place of the widget claims        |

  @state:error
  Scenario Outline: Labels that cannot answer a read refuse it
    Given the caller watches <labels>
    When the caller reads the label of the widget "w1" through the SDK
    Then the read is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the secret appears in no rendering of the refusal, no span and no process output
    And no rejection was left unhandled

    Examples:
      | labels                                                 |
      | widget labels whose label throws the secret            |
      | widget labels whose label rejects with the secret      |
      | widget labels whose label resolves to the secret       |
      | widget labels whose label returns the secret as text   |
      | widget labels that lack the label member               |
      | null in place of the widget labels                     |

  @state:error
  Scenario: A lapsed read aborts what the labels were doing
    Given the caller watches widget labels that stay pending
    When the caller reads the label of the widget "w1" within 20 milliseconds through the SDK
    Then the read is refused DEADLINE_EXCEEDED
    And the labels saw their signal aborted

  @state:error
  Scenario Outline: Labels that cannot answer a card read refuse it
    Given the caller watches <labels>
    When the caller reads the card of the widget "w1" through the SDK
    Then the read is refused SERVICE_UNAVAILABLE with "the host could not answer"
    And the secret appears in no rendering of the refusal, no span and no process output
    And no rejection was left unhandled

    Examples:
      | labels                                              |
      | widget labels whose card throws the secret          |
      | widget labels whose card rejects with the secret    |
      | widget labels whose card resolves to the secret     |
      | widget labels whose card returns the secret as text |
      | widget labels whose card answers null               |
      | widget labels whose card answers an array           |
      | widget labels that lack the card member             |
      | null in place of the widget labels                  |

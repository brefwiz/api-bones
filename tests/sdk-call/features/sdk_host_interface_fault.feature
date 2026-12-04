# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An interface that cannot answer claims nothing

  An interface of the caller's own program answers a boolean at once. Anything
  else fails closed: the export answers that nothing was claimed, and throws
  nothing. Rust has no target here: its type system forbids each of these
  answers.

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

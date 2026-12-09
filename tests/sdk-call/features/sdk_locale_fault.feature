# SPDX-License-Identifier: MIT
@library @sdk-call @locale
Feature: A locale source of a TypeScript host that fails sends no language

  A language is a preference, never a condition of the call. Rust has no target
  here: its type system forbids each of these answers.

  @state:error
  Scenario Outline: A locale source that <fails> sends no language and the call proceeds
    Given the widgets server has the widget "w1" named "Anvil"
    And the SDK caller is "ada" of organization "acme"
    And the session's locale source <fails>
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw set no language

    Examples:
      | fails            |
      | throws           |
      | answers a number |

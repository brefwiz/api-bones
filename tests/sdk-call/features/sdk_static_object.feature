# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A package exports a static object by name

  The caller reaches the object without constructing it.

  @state:happy
  Scenario: The static store answers nothing for what it was given
    Given the static empty store was given "secret"
    When the caller reads the static empty store
    Then the static empty store holds nothing

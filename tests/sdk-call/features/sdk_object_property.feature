# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An object's object field is read as a property

  The caller reaches the held object without calling a method.

  @state:happy
  Scenario: The rack's store answers nothing for what it was given
    Given the empty store of the static rack was given "secret"
    When the caller reads the empty store of the static rack
    Then the empty store of the static rack holds nothing

  @state:happy
  Scenario: The rack is empty, also for a CommonJS caller of the packed package
    When the caller asks whether the static store rack is empty
    Then the static rack is empty
    And a CommonJS caller that requires the packed package is answered the same

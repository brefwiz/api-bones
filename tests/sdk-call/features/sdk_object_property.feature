# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: An object's object field is read as a property

  The caller reaches the held object without calling a method.

  @state:happy
  Scenario: The rack's store answers nothing for what it was given
    Given the empty store of the static rack was given "secret"
    When the caller reads the empty store of the static rack
    Then the empty store of the static rack holds nothing

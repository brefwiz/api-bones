# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A refused request names each field violation

  A caller reads the field violations of a refusal from the error itself, in
  the order the server sent them, and renders each in the viewer's locale.

  Background:
    Given the caller is anonymous

  @state:error
  Scenario: A field refusal carries each violation in detail order
    Given the widgets server refuses the widget "w1" as invalid for "/name" under "min" of 3 and for "/parts/0" under "format"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "VALIDATION_FAILED" from the emitter "" with the platform code "VALIDATION_FAILED" and the Connect code "invalid_argument"
    And the refusal carries 2 violations
    And violation 1 names the field "/name" and the rule "min" with the argument "min" of 3
    And violation 2 names the field "/parts/0" and the rule "format" with no argument
    And the violation of the field "/name" renders in "en" as "Must be at least 3."
    And the violation of the field "/name" renders in "fr" as "Doit être au moins 3."

  @state:error
  Scenario: A refusal without validation details carries an empty list
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "WIDGET_LOCKED"
    And the refusal carries 0 violations

  @state:error
  Scenario: An undecodable detail is dropped, the others kept
    Given the widgets server refuses the widget "w1" as invalid with an unreadable violation before one for "/parts/0" under "format"
    When the caller gets the widget "w1" through the SDK
    Then the call is refused with the code "VALIDATION_FAILED"
    And the refusal carries 1 violations
    And violation 1 names the field "/parts/0" and the rule "format" with no argument

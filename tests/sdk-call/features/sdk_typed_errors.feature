# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A caller reads the code and arguments of a refusal typed

  Each code of a service's error enum that declares arguments has one reader
  in every language, which answers them typed or answers nothing. Each error enum has one reader
  of its codes, which answers a declared code of its own emitter only.

  Background:
    Given the caller is anonymous

  @state:happy
  Scenario: A locked refusal reads its holder
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED" with the holder "ada"
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the locked arguments read the holder "ada"
    And the refusal reads the widget code "WIDGET_LOCKED"

  @state:happy
  Scenario: An embargoed refusal reads its instant
    Given the widgets server refuses the widget "w1" as "WIDGET_EMBARGOED" until "2026-03-01T23:30:00Z"
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the embargoed arguments read the instant 1772407800 seconds after the epoch

  @state:error
  Scenario: A refusal of another code reads no arguments
    Given the widgets server refuses the widget "w1" as "WIDGET_RETIRED"
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the refusal "WIDGET_RETIRED" reads no typed arguments
    And the refusal reads no widget code

  @state:error
  Scenario: A refusal missing a declared argument reads no arguments
    Given the widgets server refuses the widget "w1" as "WIDGET_LOCKED"
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the refusal "WIDGET_LOCKED" reads no typed arguments

  @state:happy
  Scenario: A contract refusal reads its whole number
    Given the widgets server refuses the widget "w1" as "SHORT" from the emitter "api-bones" missing 12 units
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the short arguments read 12 missing units
    And the refusal reads the stock code "SHORT"

  @state:happy
  Scenario: A contract refusal reads its real number
    Given the widgets server refuses the widget "w1" as "OVERLOADED" from the emitter "api-bones" over by 2.5 kilos
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the overloaded arguments read 2.5 excess kilos

  @state:error
  Scenario: A contract code of another emitter reads no arguments
    Given the widgets server refuses the widget "w1" as "SHORT" from the emitter "api-bones-test-service" missing 12 units
    When the caller asks for the widget "w1" to read the refusal's arguments
    Then the refusal "SHORT" reads no stock arguments
    And the refusal reads no stock code

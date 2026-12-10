# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: A caller reads the name of an enum value

  The package names the values of the enums its signatures reach, so a view
  shows the contract's own name for a number it received.

  @state:happy
  Scenario: The color of a widget reads by its contract name
    Given the widgets server answers the widget "w1" named "Anvil" with color number 1
    And the SDK caller is "ada" of organization "acme"
    When the caller gets the widget "w1" through the SDK
    Then the color of the widget reads "WIDGET_COLOR_RED"
    And the color named "WIDGET_COLOR_RED" is the color of the widget

  @state:error
  Scenario: A color number the SDK does not know has no name
    Given the widgets server answers the widget "w1" named "Anvil" with color number 7
    And the SDK caller is "ada" of organization "acme"
    When the caller gets the widget "w1" through the SDK
    Then the color of the widget has no name

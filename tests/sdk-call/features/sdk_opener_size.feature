# SPDX-License-Identifier: MIT
@library @sdk-call
Feature: The opener package commits the size of the module it ships

  A package states in sdk-size.json what it ships, and the module an
  installed package loads is of that size.

  @state:happy
  Scenario: The opener answers its call with a module of the committed size
    Given the peer SDK opened as "ada" in "acme"
    When the caller asks the peer SDK who the caller is
    Then the server read the bearer of "ada" in "acme" on "WhoAmI"
    And the opener package ships a module within 1 percent of the size it commits

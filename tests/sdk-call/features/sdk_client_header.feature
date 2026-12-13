# SPDX-License-Identifier: MIT
@library @sdk-call @client-header
Feature: An SDK call names the SDK that sends it

  Every call of a generated SDK states its language, version, core version and
  runtime in x-client-sdk. A value the caller's credential carries under that
  name is sent in its place, as written, and the call is never refused over it.

  Background:
    Given the widgets server has the widget "w1" named "Anvil"
    And the SDK caller is "ada" of organization "acme"

  @state:happy
  Scenario: A call names its SDK
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw named the SDK of this language

  @state:edge
  Scenario: A value the product states is sent in place of the SDK's own
    Given the credential source answers a credential with the header "x-client-sdk"
    When the caller gets the widget "w1" through the SDK
    Then the response is the widget "w1" named "Anvil"
    And the last request the server saw named its SDK "from-the-credential"
